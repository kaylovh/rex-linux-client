//! Moving a file or a folder, and the checks copies and moves share. A move inside one file
//! system is a rename; otherwise it is a copy whose source is removed only once everything
//! is known to have arrived.

use std::time::SystemTime;

use crate::transfer::{CopyError, Flow, Progress, copy_file};
use crate::{FileSystem, FsError, Kind, join, parent};

/// The last part of a path.
pub fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// `path` is `dir` or something in it.
pub fn within(path: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    path == dir || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
}

/// The paths that are not inside another one of them: acting on these acts on all.
pub fn top_paths(paths: &[String]) -> Vec<String> {
    paths.iter().filter(|p| !paths.iter().any(|o| o != *p && within(p, o))).cloned().collect()
}

/// One thing to copy or move, and the name it gets at the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub src: String,
    pub name: String,
    /// Something is there under `name`.
    pub exists: bool,
    /// A name that is free.
    pub free: String,
}

/// The names `sources` get in a folder where `taken` says what is there. Two sources with one
/// name don't meet: the later ones get a free name.
pub fn target_names(sources: &[String], taken: impl Fn(&str) -> bool) -> Vec<Target> {
    let mut used: std::collections::HashSet<String> = Default::default();
    let mut out = Vec::new();
    for src in sources {
        let base = base_name(src).to_string();
        let name = if used.contains(&base) { crate::transfer::unique_name(|n| used.contains(n) || taken(n), &base) } else { base };
        used.insert(name.clone());
        let exists = taken(&name);
        let free = if exists { crate::transfer::unique_name(|n| used.contains(n) || taken(n), &name) } else { name.clone() };
        used.insert(free.clone());
        out.push(Target { src: src.clone(), name, exists, free });
    }
    out
}

/// Whether `dst_dir` is the folder `src_path` is in (both on `fs`, however written).
pub fn same_folder(fs: &dyn FileSystem, src_path: &str, dst_dir: &str) -> bool {
    let Some(from) = parent(src_path.trim_end_matches('/')) else { return false };
    let real = |p: &str| fs.resolve(p).unwrap_or_else(|_| p.trim_end_matches('/').to_string());
    real(&from) == real(dst_dir)
}

/// Inside, when `src_path` is a folder and `dst_dir` is it or in it.
pub fn check_not_inside(src: &dyn FileSystem, src_path: &str, dst_dir: &str) -> Result<(), CopyError> {
    if src.stat(src_path).map_err(CopyError::Fs)?.kind != Kind::Dir {
        return Ok(());
    }
    let real = |p: &str| src.resolve(p).unwrap_or_else(|_| p.trim_end_matches('/').to_string());
    if within(&real(dst_dir), &real(src_path)) { Err(CopyError::Inside) } else { Ok(()) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    /// Under the top item; empty for the item itself.
    rel: String,
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
    mode: Option<u32>,
}

/// What is at `path` now, folders before what is in them, and how many links or special
/// files a copy would leave out.
fn snapshot(fs: &dyn FileSystem, path: &str) -> Result<(Vec<Seen>, usize), FsError> {
    fn walk(fs: &dyn FileSystem, dir: &str, rel: &str, out: &mut Vec<Seen>, skipped: &mut usize) -> Result<(), FsError> {
        let listing = fs.list(dir)?;
        if listing.truncated {
            return Err(FsError::Other("the folder's listing is incomplete".into()));
        }
        let mut entries = listing.entries;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        for e in entries {
            let r = format!("{rel}/{}", e.name);
            match e.kind {
                Kind::Dir => {
                    out.push(Seen { rel: r.clone(), dir: true, size: 0, modified: None, mode: e.mode });
                    walk(fs, &join(dir, &e.name), &r, out, skipped)?;
                }
                Kind::File => out.push(Seen { rel: r, dir: false, size: e.size.unwrap_or(0), modified: e.modified, mode: e.mode }),
                _ => *skipped += 1,
            }
        }
        Ok(())
    }
    // A link given itself is followed, as in a copy.
    let top = fs.stat_target(path)?;
    let mut out = Vec::new();
    let mut skipped = 0;
    match top.kind {
        Kind::Dir => {
            out.push(Seen { rel: String::new(), dir: true, size: 0, modified: None, mode: top.mode });
            walk(fs, path, "", &mut out, &mut skipped)?;
        }
        Kind::File => out.push(Seen { rel: String::new(), dir: false, size: top.size.unwrap_or(0), modified: top.modified, mode: top.mode }),
        _ => skipped += 1,
    }
    Ok((out, skipped))
}

/// Gives what was copied to `dst_path` the permissions it has at `src_path`, where that works.
pub fn copy_modes(src: &dyn FileSystem, src_path: &str, dst: &dyn FileSystem, dst_path: &str) {
    if let Ok((seen, _)) = snapshot(src, src_path) {
        set_modes(dst, dst_path, &seen);
    }
}

fn set_modes(dst: &dyn FileSystem, dst_path: &str, seen: &[Seen]) {
    // What is in a folder first: the folder may become read-only.
    for s in seen.iter().rev() {
        if let Some(m) = s.mode {
            let _ = dst.set_mode(&format!("{dst_path}{}", s.rel), m & 0o777);
        }
    }
}

/// Whether two files hold the same bytes.
fn same_content(a: &dyn FileSystem, ap: &str, b: &dyn FileSystem, bp: &str) -> Result<bool, FsError> {
    const PIECE: usize = 1 << 20;
    let mut at = 0u64;
    loop {
        let x = a.read_chunk(ap, at, PIECE)?;
        let y = b.read_chunk(bp, at, PIECE)?;
        if x != y {
            return Ok(false);
        }
        if x.is_empty() {
            return Ok(true);
        }
        at += x.len() as u64;
    }
}

/// Moves `src_path` into `dst_dir` as `dst_name`. `same_fs`: both are one machine's files. A
/// folder is merged into one already there with `overwrite`, which replaces files.
#[allow(clippy::too_many_arguments)]
pub fn move_item(
    src: &dyn FileSystem,
    src_path: &str,
    dst: &dyn FileSystem,
    dst_dir: &str,
    dst_name: &str,
    same_fs: bool,
    overwrite: bool,
    on: &mut dyn FnMut(Progress) -> Flow,
) -> Result<(), CopyError> {
    let src_path = src_path.trim_end_matches('/');
    check_not_inside(src, src_path, dst_dir)?;
    let to = join(dst_dir, dst_name);
    let kind = src.stat(src_path).map_err(CopyError::Fs)?.kind;
    if same_fs {
        let there = dst.stat(&to).ok().map(|e| e.kind);
        if same_folder(dst, src_path, dst_dir) && base_name(src_path) == dst_name {
            return Ok(());
        }
        let renamed = match there {
            None => src.rename(src_path, &to),
            Some(_) if !overwrite => return Err(CopyError::Exists),
            Some(k) if k != Kind::Dir && kind != Kind::Dir => dst.replace(src_path, &to),
            // Into a folder already there: copied over it.
            Some(_) => Err(FsError::Unsupported(String::new())),
        };
        match renamed {
            Ok(()) => return Ok(()),
            Err(FsError::Exists) => return Err(CopyError::Exists),
            // Another disk, or a server that can't: copied, then removed.
            Err(FsError::Other(_) | FsError::Unsupported(_)) => {}
            Err(e) => return Err(CopyError::Fs(e)),
        }
    }
    let (seen, skipped) = snapshot(src, src_path).map_err(CopyError::Fs)?;
    if skipped > 0 {
        return Err(CopyError::HasLinks(skipped));
    }
    // The caller's last chance to stop, before anything there changes.
    let total: u64 = seen.iter().map(|s| s.size).sum();
    let go = |f: Flow| match f {
        Flow::Go => Ok(()),
        Flow::Cancel => Err(CopyError::Canceled),
        Flow::Abort => Err(CopyError::Aborted),
    };
    go(on(Progress { done: 0, total }))?;
    let mut done = 0u64;
    for s in &seen {
        let (from, at) = (format!("{src_path}{}", s.rel), format!("{to}{}", s.rel));
        if s.dir {
            match dst.create_dir(&at) {
                Ok(()) => {}
                Err(FsError::Exists) if dst.stat(&at).is_ok_and(|e| e.kind == Kind::Dir) => {}
                Err(FsError::Exists) => return Err(CopyError::Exists),
                Err(e) => return Err(CopyError::Fs(e)),
            }
            continue;
        }
        // Already there from a run that stopped: taken only when it is the same file.
        let there = dst.stat(&at).ok();
        let whole = !overwrite && there.as_ref().is_some_and(|e| e.kind == Kind::File && e.size == Some(s.size));
        if whole && same_content(src, &from, dst, &at).map_err(CopyError::Fs)? {
            done += s.size;
            go(on(Progress { done, total }))?;
            continue;
        }
        if there.is_some() && !overwrite {
            return Err(CopyError::Exists);
        }
        let base = done;
        copy_file(src, &from, dst, &at, false, overwrite, &mut |p| on(Progress { done: base + p.done, total }))?;
        done += s.size;
    }
    set_modes(dst, &to, &seen);
    // Everything arrived, and nothing changed meanwhile?
    for s in &seen {
        let e = dst.stat_target(&format!("{to}{}", s.rel)).map_err(CopyError::Fs)?;
        if e.is_dir() != s.dir || (!s.dir && e.size != Some(s.size)) {
            return Err(CopyError::SourceChanged);
        }
    }
    if snapshot(src, src_path).map_err(CopyError::Fs)? != (seen, 0) {
        return Err(CopyError::SourceChanged);
    }
    go(on(Progress { done, total }))?;
    src.remove(src_path).map_err(CopyError::NotRemoved)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::local::LocalFs;
    use crate::transfer::tests::root;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    fn go() -> impl FnMut(Progress) -> Flow {
        |_| Flow::Go
    }

    /// The move cases between two file systems (both rooted in local folders).
    pub(crate) fn move_cases(src: &dyn FileSystem, a: &str, dst: &dyn FileSystem, b: &str, same: bool) {
        // A folder with an executable, an empty folder and odd names.
        fs::create_dir_all(format!("{a}/proj/empty")).unwrap();
        fs::write(format!("{a}/proj/-run 中文.sh"), b"#!/bin/sh\n").unwrap();
        fs::set_permissions(format!("{a}/proj/-run 中文.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        move_item(src, &format!("{a}/proj"), dst, b, "proj", same, false, &mut go()).unwrap();
        assert!(!fs::exists(format!("{a}/proj")).unwrap());
        assert!(fs::metadata(format!("{b}/proj/empty")).unwrap().is_dir());
        assert_eq!(fs::metadata(format!("{b}/proj/-run 中文.sh")).unwrap().permissions().mode() & 0o777, 0o755);

        // Taken: refused, both kept; with overwrite it is replaced.
        fs::write(format!("{a}/f"), b"mine").unwrap();
        fs::write(format!("{b}/f"), b"their").unwrap();
        assert_eq!(move_item(src, &format!("{a}/f"), dst, b, "f", same, false, &mut go()), Err(CopyError::Exists));
        assert_eq!(fs::read(format!("{a}/f")).unwrap(), b"mine");
        assert_eq!(fs::read(format!("{b}/f")).unwrap(), b"their");
        move_item(src, &format!("{a}/f"), dst, b, "f", same, true, &mut go()).unwrap();
        assert!(!fs::exists(format!("{a}/f")).unwrap());
        assert_eq!(fs::read(format!("{b}/f")).unwrap(), b"mine");

        // Over a folder: merged.
        fs::create_dir_all(format!("{a}/m/sub")).unwrap();
        fs::write(format!("{a}/m/sub/new"), b"new").unwrap();
        fs::create_dir_all(format!("{b}/m/sub")).unwrap();
        fs::write(format!("{b}/m/sub/old"), b"old").unwrap();
        move_item(src, &format!("{a}/m"), dst, b, "m", same, true, &mut go()).unwrap();
        assert!(!fs::exists(format!("{a}/m")).unwrap());
        assert_eq!(fs::read(format!("{b}/m/sub/new")).unwrap(), b"new");
        assert_eq!(fs::read(format!("{b}/m/sub/old")).unwrap(), b"old");

        // A file never replaces a folder, nor a folder a file.
        fs::write(format!("{a}/x"), b"x").unwrap();
        fs::create_dir(format!("{b}/x")).unwrap();
        assert!(move_item(src, &format!("{a}/x"), dst, b, "x", same, true, &mut go()).is_err());
        assert!(fs::exists(format!("{a}/x")).unwrap() && fs::metadata(format!("{b}/x")).unwrap().is_dir());
        fs::create_dir(format!("{a}/y")).unwrap();
        fs::write(format!("{b}/y"), b"y").unwrap();
        assert!(move_item(src, &format!("{a}/y"), dst, b, "y", same, true, &mut go()).is_err());
        assert!(fs::exists(format!("{a}/y")).unwrap() && fs::read(format!("{b}/y")).unwrap() == b"y");

        // Into itself.
        fs::create_dir_all(format!("{a}/self/in")).unwrap();
        assert_eq!(move_item(src, &format!("{a}/self"), src, &format!("{a}/self/in"), "self", true, false, &mut go()), Err(CopyError::Inside));
        assert!(fs::exists(format!("{a}/self/in")).unwrap());
    }

    #[test]
    fn local_moves() {
        move_cases(&LocalFs, &root("mv-a"), &LocalFs, &root("mv-b"), true);
        // As between machines.
        move_cases(&LocalFs, &root("mv-c"), &LocalFs, &root("mv-d"), false);
    }

    #[test]
    fn a_link_moves_as_itself_on_one_machine() {
        let (a, b) = (root("mvl-a"), root("mvl-b"));
        fs::write(format!("{a}/t"), b"t").unwrap();
        symlink(format!("{a}/t"), format!("{a}/l")).unwrap();
        move_item(&LocalFs, &format!("{a}/l"), &LocalFs, &b, "l", true, false, &mut go()).unwrap();
        assert!(fs::symlink_metadata(format!("{b}/l")).unwrap().is_symlink());
        assert!(fs::exists(format!("{a}/t")).unwrap());
    }

    #[test]
    fn links_inside_keep_a_folder_where_it_is() {
        let (a, b) = (root("mvk-a"), root("mvk-b"));
        fs::create_dir(format!("{a}/d")).unwrap();
        symlink("/etc", format!("{a}/d/l")).unwrap();
        assert_eq!(move_item(&LocalFs, &format!("{a}/d"), &LocalFs, &b, "d", false, false, &mut go()), Err(CopyError::HasLinks(1)));
        assert!(fs::exists(format!("{a}/d/l")).unwrap() && !fs::exists(format!("{b}/d")).unwrap());
    }

    #[test]
    fn a_source_changed_or_canceled_meanwhile_is_kept() {
        let (a, b) = (root("mvc-a"), root("mvc-b"));
        fs::create_dir(format!("{a}/d")).unwrap();
        fs::write(format!("{a}/d/one"), b"1").unwrap();
        let mut n = 0;
        let r = move_item(&LocalFs, &format!("{a}/d"), &LocalFs, &b, "d", false, false, &mut |_| {
            n += 1;
            if n == 2 {
                fs::write(format!("{a}/d/two"), b"2").unwrap();
            }
            Flow::Go
        });
        assert_eq!(r, Err(CopyError::SourceChanged));
        assert_eq!(fs::read(format!("{a}/d/two")).unwrap(), b"2");
        // Tried again: what arrived is taken, the rest follows.
        move_item(&LocalFs, &format!("{a}/d"), &LocalFs, &b, "d", false, false, &mut go()).unwrap();
        assert!(!fs::exists(format!("{a}/d")).unwrap());
        assert_eq!(fs::read(format!("{b}/d/two")).unwrap(), b"2");

        fs::write(format!("{a}/e"), b"e").unwrap();
        assert_eq!(move_item(&LocalFs, &format!("{a}/e"), &LocalFs, &b, "e", false, false, &mut |_| Flow::Cancel), Err(CopyError::Canceled));
        assert!(fs::exists(format!("{a}/e")).unwrap() && !fs::exists(format!("{b}/e")).unwrap());

        // Tried again with another file of that size there: not the same, so nothing is lost.
        fs::write(format!("{b}/e"), b"E").unwrap();
        assert_eq!(move_item(&LocalFs, &format!("{a}/e"), &LocalFs, &b, "e", false, false, &mut go()), Err(CopyError::Exists));
        assert_eq!(fs::read(format!("{a}/e")).unwrap(), b"e");
    }

    #[test]
    fn moving_to_where_it_is_changes_nothing() {
        let a = root("mvs");
        fs::write(format!("{a}/f"), b"f").unwrap();
        symlink(&a, format!("{a}-link")).ok();
        for dir in [a.clone(), format!("{a}/"), format!("{a}-link")] {
            assert!(same_folder(&LocalFs, &format!("{a}/f"), &dir), "{dir}");
            move_item(&LocalFs, &format!("{a}/f"), &LocalFs, &dir, "f", true, true, &mut go()).unwrap();
            assert_eq!(fs::read(format!("{a}/f")).unwrap(), b"f");
        }
        let _ = fs::remove_file(format!("{a}-link"));
    }

    #[test]
    fn paths_and_names() {
        let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(top_paths(&v(&["/a/b", "/a", "/ab", "/a/b/c"])), v(&["/a", "/ab"]));
        assert!(within("/a/b", "/a/") && within("/x", "/") && !within("/ab", "/a"));
        let t = target_names(&v(&["/1/x", "/2/x", "/3/y"]), |n| n == "y" || n == "x (1)");
        assert_eq!((t[0].name.as_str(), t[0].exists), ("x", false));
        assert_eq!((t[1].name.as_str(), t[1].exists), ("x (2)", false));
        assert_eq!((t[2].name.as_str(), t[2].exists, t[2].free.as_str()), ("y", true, "y (1)"));
    }
}
