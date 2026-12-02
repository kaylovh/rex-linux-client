//! Opening a file with this computer's default app. One from another machine is first fetched
//! into a folder of its own in the cache, read-only: what is saved there goes nowhere.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use files::transfer::{CopyError, Flow, Progress, copy_file};
use files::{FileSystem, FsError, Kind};

/// How long a fetched copy is kept.
pub const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// A folder under `base` no other copy uses (not made yet).
pub fn copy_dir(base: &Path) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    base.join(format!("{now:x}-{:x}-{:x}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)))
}

/// Makes the folder for a copy, and the one it is in, for this user only.
fn make_private(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true).mode(0o700);
    for d in dir.parent().into_iter().chain([dir]) {
        b.create(d)?;
        fs::set_permissions(d, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A file to open, not a folder or something that could block.
pub fn check_file(fs: &dyn FileSystem, path: &str) -> Result<Option<u64>, FsError> {
    match fs.stat_target(path)? {
        e if e.kind == Kind::File => Ok(e.size),
        _ => Err(FsError::Unsupported("not a file".into())),
    }
}

/// Fetches `path` to `dir`/`name`, always from the start, and leaves it read-only. Less than
/// the size the source gave is a failure. Blocks.
pub fn fetch(src: &dyn FileSystem, path: &str, dir: &str, name: &str, on: &mut dyn FnMut(Progress) -> Flow) -> Result<(), CopyError> {
    let size = check_file(src, path).map_err(CopyError::Fs)?;
    make_private(Path::new(dir)).map_err(|e| CopyError::Fs(FsError::Other(e.to_string())))?;
    let dst = files::local::LocalFs;
    let to = files::join(dir, name);
    let got = copy_file(src, path, &dst, &to, false, true, on)?;
    if size.is_some_and(|s| got < s) {
        let _ = dst.remove(&to);
        return Err(CopyError::Fs(FsError::Gone("the file arrived incomplete".into())));
    }
    dst.set_mode(&to, 0o400).map_err(CopyError::Fs)
}

/// Removes the copies under `base` older than KEEP.
pub fn sweep(base: &Path, now: SystemTime) {
    for e in fs::read_dir(base).into_iter().flatten().flatten() {
        let Ok(meta) = e.metadata() else { continue };
        let old = meta.modified().ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|age| age > KEEP);
        if meta.is_dir() && old {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// Starts the system's opener on `path`.
pub fn launch(path: &str) -> io::Result<Child> {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    Command::new(opener).arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Waits for the opener in a thread: some stay as long as the app they started. `done` hears
/// why it failed, if it did.
pub fn watch(mut child: Child, done: impl FnOnce(Option<String>) + Send + 'static) {
    std::thread::spawn(move || {
        done(match child.wait() {
            Ok(s) if s.success() => None,
            Ok(s) => Some(s.to_string()),
            Err(e) => Some(e.to_string()),
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use files::local::LocalFs;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rexa-open-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn go(_: Progress) -> Flow {
        Flow::Go
    }

    #[test]
    fn a_fetched_copy_is_private_read_only_and_fresh() {
        let d = tmp("fetch");
        let src = d.join("it's 报告.pdf");
        fs::write(&src, b"v1").unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(0o755)).unwrap();
        let base = d.join("cache/open");
        let dir = copy_dir(&base);
        assert_ne!(dir, copy_dir(&base));
        let (s, to) = (src.to_str().unwrap(), dir.to_str().unwrap());
        // A part left by an earlier try isn't continued.
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("it's 报告.pdf.part"), b"x").unwrap();
        fetch(&LocalFs, s, to, "it's 报告.pdf", &mut go).unwrap();
        let copy = dir.join("it's 报告.pdf");
        assert_eq!(fs::read(&copy).unwrap(), b"v1");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&copy), mode(&dir), mode(&base)), (0o400, 0o700, 0o700));
        // Again into the same place (a retry) replaces it.
        fs::write(&src, b"v2").unwrap();
        fetch(&LocalFs, s, to, "it's 报告.pdf", &mut go).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"v2");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn folders_missing_files_and_canceled_fetches_leave_nothing_to_open() {
        let d = tmp("refuse");
        fs::write(d.join("a"), b"abc").unwrap();
        let dir = d.join("c/x");
        let to = dir.to_str().unwrap();
        assert!(fetch(&LocalFs, d.to_str().unwrap(), to, "a", &mut go).is_err());
        assert!(fetch(&LocalFs, d.join("no").to_str().unwrap(), to, "a", &mut go).is_err());
        assert_eq!(fetch(&LocalFs, d.join("a").to_str().unwrap(), to, "a", &mut |_| Flow::Cancel), Err(CopyError::Canceled));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_source_that_ends_early_fails() {
        // A file that shrinks while it is read: the size was given before.
        let d = tmp("short");
        let src = d.join("a");
        fs::write(&src, vec![1u8; 10]).unwrap();
        let dir = d.join("c/x");
        let s2 = src.clone();
        let got = fetch(&LocalFs, src.to_str().unwrap(), dir.to_str().unwrap(), "a", &mut |_| {
            fs::write(&s2, b"12").unwrap();
            Flow::Go
        });
        assert!(matches!(got, Err(CopyError::Fs(FsError::Gone(_)))), "{got:?}");
        assert!(!dir.join("a").exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn only_old_copies_are_swept() {
        let d = tmp("sweep");
        fs::create_dir_all(d.join("one")).unwrap();
        fs::write(d.join("one/f"), b"x").unwrap();
        fs::set_permissions(d.join("one/f"), fs::Permissions::from_mode(0o400)).unwrap();
        fs::write(d.join("stray"), b"x").unwrap();
        let outside = tmp("outside");
        fs::write(outside.join("keep"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, d.join("link")).unwrap();
        let now = SystemTime::now();
        sweep(&d, now);
        assert!(d.join("one/f").exists());
        sweep(&d, now + KEEP + Duration::from_secs(60));
        assert!(!d.join("one").exists());
        // Neither a file nor what a link leads to is touched.
        assert!(d.join("stray").exists() && outside.join("keep").exists());
        sweep(&d.join("missing"), now);
        let _ = fs::remove_dir_all(&d);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn a_failed_opener_says_so() {
        for (cmd, ok) in [("true", true), ("false", false)] {
            let (tx, rx) = std::sync::mpsc::channel();
            watch(Command::new(cmd).spawn().unwrap(), move |why| tx.send(why).unwrap());
            assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap().is_none(), ok);
        }
    }
}
