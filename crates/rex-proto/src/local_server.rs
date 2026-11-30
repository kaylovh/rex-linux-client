//! Starts the user's own Rex server on this computer.
//!
//! The server must not live in this app's systemd unit: its sessions would end with the unit,
//! when it is stopped or when something in it runs out of memory. So the `rex.service` user
//! unit that Rex's packages install is started (once; nothing is enabled), or `rex server
//! start` runs in a scope of its own where there is systemd but no such unit.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartError {
    /// There is no rex command on this computer.
    NoRex,
    /// What the command said.
    Failed(String),
    Timeout,
}

const UNIT: &str = "rex.service";
const START_TIMEOUT: Duration = Duration::from_secs(30);
const ASK_TIMEOUT: Duration = Duration::from_secs(5);

/// Starts the server and waits until it is up. Blocks.
pub fn start() -> Result<(), StartError> {
    let load_state = run(&["systemctl", "--user", "show", "-p", "LoadState", "--value", UNIT].map(OsString::from), ASK_TIMEOUT).ok();
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let rex = find_rex(&std::env::var_os("PATH").unwrap_or_default(), &home);
    let argv = start_argv(load_state.as_deref(), rex)?;
    run(&argv, START_TIMEOUT).map(drop)
}

/// The command that starts the server. `load_state` is what the systemd user manager says
/// about the unit, None when there is no user manager to ask.
fn start_argv(load_state: Option<&str>, rex: Option<PathBuf>) -> Result<Vec<OsString>, StartError> {
    if load_state.map(str::trim) == Some("loaded") {
        return Ok(["systemctl", "--user", "start", UNIT].map(OsString::from).to_vec());
    }
    let rex = rex.ok_or(StartError::NoRex)?;
    let mut argv: Vec<OsString> = match load_state {
        Some(_) => ["systemd-run", "--user", "--scope", "--collect", "--quiet", "--"].map(OsString::from).to_vec(),
        None => Vec::new(),
    };
    argv.push(rex.into());
    argv.extend(["server", "start"].map(OsString::from));
    Ok(argv)
}

/// The rex command: on PATH, or where it is usually installed (an app started from the
/// desktop doesn't have the shell's PATH).
fn find_rex(path: &OsString, home: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let usual = [
        home.join(".local/bin"),
        "/opt/homebrew/bin".into(),
        "/usr/local/bin".into(),
        home.join("Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS"),
        "/Applications/Rex.app/Contents/MacOS".into(),
    ];
    std::env::split_paths(path)
        .filter(|d| d.is_absolute())
        .chain(usual)
        .map(|d| d.join("rex"))
        .find(|f| std::fs::metadata(f).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

/// Runs a command and returns what it printed, or the first line of its complaint.
fn run(argv: &[OsString], timeout: Duration) -> Result<String, StartError> {
    let name = argv[0].to_string_lossy().into_owned();
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        // The server to start is the default one, whatever this app was told to connect to.
        .env_remove("REX_SERVER")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| StartError::Failed(format!("{name}: {e}")))?;
    let out = collect(child.stdout.take().unwrap());
    let err = collect(child.stderr.take().unwrap());
    let until = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(30)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(StartError::Timeout);
            }
            Err(e) => return Err(StartError::Failed(format!("{name}: {e}"))),
        }
    };
    // Read on their own threads; give the last words a moment to land. Not until EOF: a
    // server that went to the background may hold the pipes open.
    let settle = Instant::now() + Duration::from_millis(100);
    while Instant::now() < settle && !(Arc::strong_count(&out) == 1 && Arc::strong_count(&err) == 1) {
        std::thread::sleep(Duration::from_millis(10));
    }
    if status.success() {
        return Ok(out.lock().unwrap().join("\n"));
    }
    let why = err.lock().unwrap().iter().map(|l| l.trim()).find(|l| !l.is_empty()).map(|l| l.trim_start_matches("Error: ").to_string());
    Err(StartError::Failed(why.unwrap_or_else(|| format!("{name}: {status}"))))
}

/// The lines of a pipe as they come, read on a thread that lets go of them at EOF.
fn collect(pipe: impl std::io::Read + Send + 'static) -> Arc<Mutex<Vec<String>>> {
    use std::io::BufRead;
    let lines = Arc::new(Mutex::new(Vec::new()));
    let to = lines.clone();
    std::thread::spawn(move || {
        for l in std::io::BufReader::new(pipe).lines().map_while(Result::ok) {
            let mut to = to.lock().unwrap();
            if to.len() < 100 {
                to.push(l);
            }
        }
    });
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only stand-in commands here: start() itself would start the user's real server.

    fn sh(script: &str, timeout: Duration) -> Result<String, StartError> {
        run(&["sh", "-c", script].map(OsString::from), timeout)
    }

    fn words(argv: Result<Vec<OsString>, StartError>) -> String {
        argv.unwrap().iter().map(|w| w.to_string_lossy()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn unit_else_scope_else_plain() {
        let rex = || Some(PathBuf::from("/x/rex"));
        assert_eq!(words(start_argv(Some("loaded\n"), rex())), "systemctl --user start rex.service");
        // The unit names its own rex.
        assert_eq!(words(start_argv(Some("loaded"), None)), "systemctl --user start rex.service");
        for s in ["not-found", "masked"] {
            assert_eq!(words(start_argv(Some(s), rex())), "systemd-run --user --scope --collect --quiet -- /x/rex server start");
        }
        assert_eq!(words(start_argv(None, rex())), "/x/rex server start");
        assert_eq!(start_argv(Some("not-found"), None), Err(StartError::NoRex));
        assert_eq!(start_argv(None, None), Err(StartError::NoRex));
    }

    #[test]
    fn finds_rex_on_path_then_at_home() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("rexa-find-rex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (bin, home) = (d.join("bin"), d.join("home"));
        for dir in [bin.clone(), home.join(".local/bin")] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("rex"), "").unwrap();
        }
        let set = |p: &Path, mode| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
        set(&home.join(".local/bin/rex"), 0o755);
        // One that can't be run doesn't count.
        set(&bin.join("rex"), 0o644);
        assert_eq!(find_rex(&bin.clone().into(), &home), Some(home.join(".local/bin/rex")));
        set(&bin.join("rex"), 0o755);
        assert_eq!(find_rex(&bin.clone().into(), &home), Some(bin.join("rex")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn says_why_it_failed() {
        let t = Duration::from_secs(5);
        assert_eq!(sh("echo loaded", t).as_deref().map(str::trim), Ok("loaded"));
        assert_eq!(sh("echo 'Error: no room' >&2; echo more >&2; exit 1", t), Err(StartError::Failed("no room".into())));
        assert!(matches!(sh("exit 3", t), Err(StartError::Failed(w)) if w.contains('3')));
        assert!(matches!(run(&["/nonexistent/rex".into()], t), Err(StartError::Failed(w)) if w.contains("/nonexistent/rex")));
    }

    #[test]
    fn a_server_left_holding_the_pipes_does_not_hang_it() {
        let begin = Instant::now();
        assert!(sh("sleep 5 & exit 0", Duration::from_secs(4)).is_ok());
        assert!(begin.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn gives_up_after_the_timeout() {
        let begin = Instant::now();
        assert_eq!(sh("exec sleep 30", Duration::from_millis(200)), Err(StartError::Timeout));
        assert!(begin.elapsed() < Duration::from_secs(2));
    }
}
