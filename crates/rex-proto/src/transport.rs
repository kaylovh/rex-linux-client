//! Where a Rex server is and how to reach it: a unix socket, or a command (usually ssh)
//! whose stdin/stdout is bridged to the server by `rex __internal dial-stdio`.

use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::ws::Stream;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    Unix(PathBuf),
    /// argv of a stdio bridge command
    Command(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "bad server address: {}", self.0)
    }
}
impl std::error::Error for ParseError {}

/// Put in front of a remote command so a non-interactive ssh shell finds rex.
pub const REMOTE_PATH: &str = "PATH=\"$PATH:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:/Applications/Rex.app/Contents/MacOS:/Applications/Rex.app/Contents/Resources:$HOME/Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS\"; export PATH; ";

/// Where Rex.app on a Mac keeps its rex CLI, under the home folder.
pub const MAC_REX_DIR: &str = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS";

/// it's -> 'it'\''s', for the remote shell
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Splits a command line into words, honouring '...' and "..." quotes and \ escapes.
fn split_words(s: &str) -> Result<Vec<String>, ParseError> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err(ParseError(s.into())),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => cur.extend(chars.next()),
                        Some(c) => cur.push(c),
                        None => return Err(ParseError(s.into())),
                    }
                }
            }
            '\\' => {
                in_word = true;
                cur.extend(chars.next());
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                cur.push(c);
            }
        }
    }
    if in_word {
        words.push(cur);
    }
    Ok(words)
}

/// Where the shared ssh sockets go: $XDG_RUNTIME_DIR, else a folder only this user can use.
/// Not $TMPDIR: on macOS it is so long that a socket's path in it goes over the 104 byte limit.
fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| {
        // SAFETY: getuid has no preconditions.
        PathBuf::from(format!("/tmp/rexa-{}", unsafe { libc::getuid() }))
    })
}

/// Makes `dir` if it's missing; whether it is a real folder of this user's that nobody else
/// can use (in /tmp anyone could have made it first).
fn private_dir(dir: &std::path::Path) -> bool {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    let _ = std::fs::DirBuilder::new().mode(0o700).create(dir);
    // SAFETY: getuid has no preconditions.
    std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.uid() == unsafe { libc::getuid() } && m.mode() & 0o077 == 0)
}

impl Endpoint {
    /// unix:///path, /path, ssh://[user@]host[:port][#hop], cmd:<argv words>, or anything
    /// else (a host label, host:port), which the rex CLI reaches for us.
    pub fn parse(s: &str) -> Result<Endpoint, ParseError> {
        if let Some(p) = s.strip_prefix("unix://") {
            return Ok(Endpoint::Unix(p.into()));
        }
        if s.starts_with('/') {
            return Ok(Endpoint::Unix(s.into()));
        }
        if let Some(c) = s.strip_prefix("cmd:") {
            let argv = split_words(c)?;
            if argv.is_empty() {
                return Err(ParseError(s.into()));
            }
            return Ok(Endpoint::Command(argv));
        }
        if let Some(rest) = s.strip_prefix("ssh://") {
            let mut rest = rest.trim_end_matches('/');
            let mut hop = "";
            if let Some(i) = rest.find('#') {
                hop = &rest[i + 1..];
                rest = rest[..i].trim_end_matches('/');
            }
            let (mut argv, host) = ssh_argv(rest).ok_or_else(|| ParseError(s.into()))?;
            argv.push(host);
            argv.push(if hop.is_empty() {
                format!("{REMOTE_PATH}exec rex __internal dial-stdio")
            } else {
                format!("{REMOTE_PATH}exec rex --server {} __internal dial-stdio", shell_quote(hop))
            });
            return Ok(Endpoint::Command(argv));
        }
        if s.is_empty() {
            return Err(ParseError(s.into()));
        }
        Ok(Endpoint::Command(
            ["rex", "--server", s, "__internal", "dial-stdio"].iter().map(|s| s.to_string()).collect(),
        ))
    }

    /// The local server: `$REX_SERVER` if set, else the platform's default socket.
    pub fn default_local() -> Endpoint {
        if let Ok(s) = std::env::var("REX_SERVER")
            && let Ok(ep) = Endpoint::parse(&s)
        {
            return ep;
        }
        Self::platform_default()
    }

    /// The socket of the user's own server on this computer.
    fn platform_default() -> Endpoint {
        if cfg!(target_os = "macos") {
            let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            return Endpoint::Unix(home.join("Library/Application Support/rex/server.sock"));
        }
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        Endpoint::Unix(PathBuf::from(format!("/run/user/{uid}/rex/server.sock")))
    }

    /// Whether this is the user's own server on this computer, which
    /// [`crate::local_server::start`] starts.
    pub fn is_platform_default(&self) -> bool {
        *self == Self::platform_default()
    }

    /// Ends the shared ssh connection (ControlMaster) this address goes through, if it has
    /// one, so the next connect makes a fresh one: after a sleep or a network change the old
    /// one can hang without failing. Waits at most a few seconds.
    pub fn drop_shared(&self) {
        let Some(argv) = self.shared_exit_argv() else { return };
        let Ok(mut child) = Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else {
            return;
        };
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < until {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    /// `ssh <options> -O exit <host>` for an ssh command with a ControlPath, else None.
    fn shared_exit_argv(&self) -> Option<Vec<String>> {
        let Endpoint::Command(argv) = self else { return None };
        if argv.first().map(String::as_str) != Some("ssh") || argv.len() < 3 || !argv.iter().any(|a| a.starts_with("ControlPath=")) {
            return None;
        }
        // The last word is the remote command, the one before it the host.
        let host = argv[argv.len() - 2].clone();
        let mut out = argv[..argv.len() - 2].to_vec();
        out.extend(["-O".to_string(), "exit".to_string(), host]);
        Some(out)
    }

    /// Opens a byte stream. A command that writes nothing within `timeout` is killed, so a
    /// hung ssh can't block forever; one that exits early fails the first read with the last
    /// line it wrote to stderr.
    pub fn connect(&self, timeout: Duration) -> io::Result<Stream> {
        match self {
            Endpoint::Unix(path) => {
                let s = UnixStream::connect(path)?;
                let r = s.try_clone()?;
                let c = s.try_clone()?;
                Ok(Stream {
                    reader: Box::new(r),
                    writer: Box::new(s),
                    closer: Arc::new(move || {
                        let _ = c.shutdown(std::net::Shutdown::Both);
                    }),
                })
            }
            Endpoint::Command(argv) => {
                if argv[0] == "ssh" {
                    // Something may have cleaned /tmp since the address was parsed.
                    private_dir(&runtime_dir());
                }
                let mut child = Command::new(&argv[0])
                    .args(&argv[1..])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", argv[0])))?;
                let stdout = child.stdout.take().unwrap();
                let stdin = child.stdin.take().unwrap();
                let stderr = child.stderr.take().unwrap();
                let last_err = Arc::new(Mutex::new(String::new()));
                {
                    let last_err = last_err.clone();
                    // Line by line: an ssh master kept alive by ControlPersist holds stderr
                    // open, so waiting for EOF would never show the reason.
                    std::thread::spawn(move || {
                        use std::io::BufRead;
                        for line in io::BufReader::new(stderr).lines() {
                            let Ok(line) = line else { break };
                            if !line.trim().is_empty() {
                                *last_err.lock().unwrap() = line.trim().to_string();
                            }
                        }
                    });
                }
                let child = Arc::new(Mutex::new(child));
                let got_data = Arc::new(AtomicBool::new(false));
                {
                    let (child, got_data) = (child.clone(), got_data.clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(timeout);
                        if !got_data.load(Ordering::Acquire) {
                            let _ = child.lock().unwrap().kill();
                        }
                    });
                }
                let closer_child = child.clone();
                Ok(Stream {
                    reader: Box::new(ChildReader { inner: stdout, child, got_data, last_err, name: argv[0].clone() }),
                    writer: Box::new(stdin),
                    closer: Arc::new(move || {
                        let mut c = closer_child.lock().unwrap();
                        let _ = c.kill();
                        if let Ok(None) = c.try_wait() {
                            // Not gone yet: reap it in the background, so no zombie is left.
                            let child = closer_child.clone();
                            std::thread::spawn(move || {
                                std::thread::sleep(Duration::from_millis(100));
                                let _ = child.lock().unwrap().wait();
                            });
                        }
                    }),
                })
            }
        }
    }
}

/// A bridge command's stdout. EOF before any byte becomes an error that says why.
struct ChildReader {
    inner: std::process::ChildStdout,
    child: Arc<Mutex<Child>>,
    got_data: Arc<AtomicBool>,
    last_err: Arc<Mutex<String>>,
    name: String,
}

impl Read for ChildReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.got_data.store(true, Ordering::Release);
            return Ok(n);
        }
        if !self.got_data.load(Ordering::Acquire) {
            let status = self.child.lock().unwrap().wait().ok();
            // stderr is read on its own thread; give it a moment to land.
            std::thread::sleep(Duration::from_millis(50));
            let why = self.last_err.lock().unwrap().clone();
            let status = status.map(|s| s.to_string()).unwrap_or_default();
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                if why.is_empty() { format!("{} {status}", self.name) } else { format!("{}: {why}", self.name) },
            ));
        }
        Ok(0)
    }
}

/// The ssh options for `[user@]host[:port]` (one shared ControlMaster connection per machine)
/// and the host to name, or None for an empty host.
fn ssh_argv(rest: &str) -> Option<(Vec<String>, String)> {
    let mut rest = rest;
    if rest.is_empty() {
        return None;
    }
    let dir = runtime_dir();
    // No safe place for the socket: one connection per use instead.
    let control_path = if private_dir(&dir) { dir.join("rexa-desktop-%C") } else { PathBuf::from("none") };
    let mut argv: Vec<String> = [
        "ssh", "-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=10",
        "-o", "ServerAliveCountMax=2",
        "-o", "ControlMaster=auto", "-o",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    argv.push(format!("ControlPath={}", control_path.display()));
    argv.extend(["-o".to_string(), "ControlPersist=60".to_string()]);
    if let Some(i) = rest.rfind(':') {
        let port = &rest[i + 1..];
        if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) {
            argv.extend(["-p".to_string(), port.to_string()]);
            rest = &rest[..i];
        }
    }
    Some((argv, rest.to_string()))
}

/// The command that starts SFTP on an ssh machine over its shared connection, or None for
/// an address that isn't a direct ssh machine (a hop through Rex, a socket, a label).
pub fn sftp_command(address: &str) -> Option<Vec<String>> {
    let rest = address.strip_prefix("ssh://")?.trim_end_matches('/');
    if rest.contains('#') {
        return None;
    }
    let (mut argv, host) = ssh_argv(rest)?;
    argv.extend(["-s".to_string(), host, "sftp".to_string()]);
    Some(argv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sftp_command_for_ssh() {
        let argv = sftp_command("ssh://me@dev:2222").unwrap();
        assert_eq!(argv[0], "ssh");
        assert!(argv.windows(2).any(|w| w == ["-p", "2222"]));
        assert!(argv.iter().any(|a| a.starts_with("ControlPath=")));
        assert_eq!(&argv[argv.len() - 3..], ["-s", "me@dev", "sftp"]);
        assert_eq!(sftp_command("ssh://me@dev#studio"), None);
        assert_eq!(sftp_command("unix:///tmp/x.sock"), None);
        assert_eq!(sftp_command("ssh://"), None);
    }
    use std::time::Instant;

    fn argv(ep: &Endpoint) -> &[String] {
        match ep {
            Endpoint::Command(a) => a,
            Endpoint::Unix(_) => panic!("not a command"),
        }
    }

    #[test]
    fn parse_ssh_with_port_user_hop() {
        let ep = Endpoint::parse("ssh://me@box:2222").unwrap();
        let a = argv(&ep);
        let p = a.iter().position(|x| x == "-p").unwrap();
        assert_eq!(a[p + 1], "2222");
        assert_eq!(a[p + 2], "me@box");
        assert!(a.last().unwrap().ends_with("exec rex __internal dial-stdio"));

        let hop = Endpoint::parse("ssh://me@mac:22/#it's P1").unwrap();
        let last = argv(&hop).last().unwrap();
        assert!(last.contains(r"exec rex --server 'it'\''s P1' __internal dial-stdio"), "{last}");
    }

    #[test]
    fn ssh_args_include_control_master() {
        let ep = Endpoint::parse("ssh://box").unwrap();
        let a = argv(&ep);
        assert!(a.iter().any(|x| x == "ControlMaster=auto"));
        assert!(a.iter().any(|x| x == "ControlPersist=60"));
        assert!(a.iter().any(|x| x.starts_with("ControlPath=") && x.ends_with("/rexa-desktop-%C")));
        assert_eq!(a[0], "ssh");
    }

    #[test]
    fn socket_dir_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("rexa-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert!(private_dir(&d));
        assert!(private_dir(&d), "made before");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!private_dir(&d), "others can enter");
        let link = d.with_extension("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&d, &link).unwrap();
        assert!(!private_dir(&link), "a link");
        std::fs::remove_file(&link).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn shared_connection_exit_command() {
        let ep = Endpoint::parse("ssh://me@box:2222").unwrap();
        let a = ep.shared_exit_argv().unwrap();
        assert_eq!(&a[a.len() - 3..], ["-O", "exit", "me@box"]);
        assert!(a.iter().any(|x| x.starts_with("ControlPath=")));
        assert!(a.windows(2).any(|w| w == ["-p", "2222"]));
        assert!(!a.iter().any(|x| x.contains("dial-stdio")));
        assert_eq!(Endpoint::parse("devbox").unwrap().shared_exit_argv(), None);
        assert_eq!(Endpoint::parse("/tmp/x.sock").unwrap().shared_exit_argv(), None);
        // Nothing to do, and it returns.
        Endpoint::parse("unix:///tmp/x.sock").unwrap().drop_shared();
    }

    #[test]
    fn only_the_default_socket_is_the_users_own_server() {
        assert!(Endpoint::platform_default().is_platform_default());
        assert!(!Endpoint::parse("unix:///tmp/other.sock").unwrap().is_platform_default());
        assert!(!Endpoint::parse("ssh://box").unwrap().is_platform_default());
    }

    #[test]
    fn parse_unix_forms() {
        assert_eq!(Endpoint::parse("unix:///a/b").unwrap(), Endpoint::Unix("/a/b".into()));
        assert_eq!(Endpoint::parse("/a/b").unwrap(), Endpoint::Unix("/a/b".into()));
        assert!(Endpoint::parse("").is_err());
    }

    #[test]
    fn host_label_goes_through_rex_cli() {
        let ep = Endpoint::parse("devbox").unwrap();
        assert_eq!(argv(&ep), ["rex", "--server", "devbox", "__internal", "dial-stdio"]);
    }

    #[test]
    fn command_endpoint_that_exits_fails_fast() {
        let ep = Endpoint::parse("cmd:sh -c 'echo nope >&2; exit 3'").unwrap();
        let start = Instant::now();
        let err = match ep.connect(Duration::from_secs(10)) {
            Err(e) => e,
            Ok(stream) => match crate::ws::connect(stream, "/api/control", "rex.control.v1") {
                Err(e) => e,
                Ok(_) => panic!("connected to a command that exited"),
            },
        };
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(err.to_string().contains("nope"), "{err}");
    }

    #[test]
    fn exit_reason_shows_even_if_stderr_stays_open() {
        // Like an ssh master left running by ControlPersist: a child keeps stderr open.
        let ep = Endpoint::parse("cmd:sh -c 'echo rex: command not found >&2; sleep 5 >/dev/null & exit 127'").unwrap();
        let start = Instant::now();
        let stream = ep.connect(Duration::from_secs(10)).unwrap();
        let err = match crate::ws::connect(stream, "/api/control", "rex.control.v1") {
            Err(e) => e,
            Ok(_) => panic!("connected"),
        };
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(err.to_string().contains("command not found"), "{err}");
    }

    #[test]
    fn silent_command_is_killed_at_timeout() {
        let ep = Endpoint::parse("cmd:sleep 30").unwrap();
        let start = Instant::now();
        let stream = ep.connect(Duration::from_millis(300)).unwrap();
        assert!(crate::ws::connect(stream, "/api/control", "rex.control.v1").is_err());
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
