//! The folder move of the real disk: one no-replace `renameat2`/`renameatx_np` through directory handles.
//! It copies, deletes and recurses into nothing. It makes only missing archive parts, one `mkdirat` each.

use std::fs::File;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;

use lobstah_core::folder::check_name;
use lobstah_core::taskmd::MAX_READ_BYTES;
use lobstah_tasks::{MoveFail, MoveReq, Parents};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, RenameFlags, fstat, mkdirat, openat, renameat_with, statat};
use rustix::io::Errno;

/// Flags for a directory handle: a symlink at the leaf is refused.
const DIR_FLAGS: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

fn open_dir(at: impl AsFd, name: &str) -> Result<OwnedFd, Errno> {
    openat(at, name, DIR_FLAGS, Mode::empty())
}

/// Opens each part below `base` as a real directory. With `create`, makes a missing part with one non-recursive `mkdirat`.
fn walk(base: &OwnedFd, parts: &[String], create: bool) -> Result<OwnedFd, ()> {
    let mut cur = base.try_clone().map_err(|_| ())?; // no-mut: moves down one part at a time
    for part in parts {
        check_name(part).map_err(|_| ())?;
        cur = match open_dir(&cur, part) {
            Ok(fd) => fd,
            Err(Errno::NOENT) if create => {
                let mode = Mode::RWXU | Mode::RGRP | Mode::XGRP | Mode::ROTH | Mode::XOTH;
                mkdirat(&cur, part.as_str(), mode).map_err(|_| ())?;
                open_dir(&cur, part).map_err(|_| ())?
            }
            Err(_) => return Err(()),
        };
    }
    Ok(cur)
}

/// `task.md` of an open directory handle, only when it is a regular file and not a symlink.
fn read_md(dir: &OwnedFd) -> Option<String> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(openat(dir, "task.md", flags, Mode::empty()).ok()?);
    if !file.metadata().ok()?.file_type().is_file() {
        return None;
    }
    let mut text = String::new(); // no-mut: read_to_string needs &mut
    file.take(MAX_READ_BYTES as u64 + 1).read_to_string(&mut text).ok()?;
    (text.len() <= MAX_READ_BYTES).then_some(text)
}

/// True when `name` below `parent` is still the directory behind the open handle.
fn same_entry(handle: &OwnedFd, parent: &OwnedFd, name: &str) -> bool {
    match (fstat(handle), statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)) {
        (Ok(a), Ok(b)) => (a.st_dev, a.st_ino) == (b.st_dev, b.st_ino),
        _ => false,
    }
}

/// The entry check, then the rename. Nothing else runs between the two.
fn rename_checked(src: &OwnedFd, from: &OwnedFd, req: &MoveReq, to: &OwnedFd) -> Result<(), MoveFail> {
    if !same_entry(src, from, &req.name) {
        return Err(MoveFail::Source);
    }
    match renameat_with(from, req.name.as_str(), to, req.to_name.as_str(), RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(Errno::EXIST | Errno::NOTEMPTY) => Err(MoveFail::Clash),
        Err(Errno::XDEV) => Err(MoveFail::Cross),
        Err(_) => Err(MoveFail::Io),
    }
}

/// `root_id` is the device and inode of the canonical root that `root_usable` checked.
/// The opened root handle must match it, else the root was swapped and nothing happens.
pub(crate) fn move_dir(root_id: (u64, u64), req: &MoveReq, verify: &dyn Fn(&str) -> bool) -> Result<(), MoveFail> {
    let root = openat(CWD, req.root.as_str(), OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
        .map_err(|_| MoveFail::Root)?;
    let opened = root.try_clone().ok().and_then(|fd| File::from(fd).metadata().ok());
    if opened.map(|m| (m.dev(), m.ino())) != Some(root_id) {
        return Err(MoveFail::Io);
    }
    if check_name(&req.name).and(check_name(&req.to_name)).is_err() {
        return Err(MoveFail::Source);
    }
    let from = walk(&root, &req.from, false).map_err(|()| MoveFail::Source)?;
    let src = match open_dir(&from, &req.name) {
        Ok(fd) => fd,
        Err(Errno::NOENT) => return Err(MoveFail::Missing),
        Err(_) => return Err(MoveFail::Source),
    };
    if !read_md(&src).is_some_and(|text| verify(&text)) {
        return Err(MoveFail::Source);
    }
    let to = walk(&root, &req.to, req.parents == Parents::Create).map_err(|()| MoveFail::Parent)?;
    rename_checked(&src, &from, req, &to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/disk-tests")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open(path: &Path) -> OwnedFd {
        openat(CWD, path, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).unwrap()
    }

    fn req() -> MoveReq {
        MoveReq {
            root: String::new(),
            from: Vec::new(),
            name: "a".into(),
            to: Vec::new(),
            to_name: "b".into(),
            parents: Parents::Existing,
        }
    }

    #[test]
    fn the_rename_runs_only_when_the_name_still_leads_to_the_checked_folder() {
        let dir = scratch("fm-swap");
        fs::create_dir(dir.join("a")).unwrap();
        let (root, src) = (open(&dir), open(&dir.join("a")));
        fs::rename(dir.join("a"), dir.join("moved")).unwrap();
        fs::create_dir(dir.join("a")).unwrap();
        assert_eq!(rename_checked(&src, &root, &req(), &root), Err(MoveFail::Source));
        assert!(dir.join("a").is_dir() && !dir.join("b").exists());
        let src = open(&dir.join("a"));
        assert_eq!(rename_checked(&src, &root, &req(), &root), Ok(()));
        assert!(dir.join("b").is_dir() && !dir.join("a").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_root_that_is_not_the_checked_one_is_refused() {
        let dir = scratch("fm-root");
        let mut r = req(); // no-mut: only the root differs
        r.root = dir.to_string_lossy().into_owned();
        assert_eq!(move_dir((0, 0), &r, &|_| true), Err(MoveFail::Io));
        let _ = fs::remove_dir_all(&dir);
    }
}
