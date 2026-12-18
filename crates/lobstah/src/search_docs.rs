//! The disk side of the search index: lists and reads `*.md` files one level below the tasks root.
//! It opens only through directory handles with `NOFOLLOW`, so a symlinked folder or file is skipped.
//! It writes, creates, renames and deletes nothing. Listing reads metadata only.

use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;

use lobstah_core::search::{DOC_MAX_BYTES, clean_path, is_doc_file, is_doc_folder};
use lobstah_tasks::{AppError, DocMeta, DocSource};
use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, openat, statat};
use rustix::io::Errno;

const DIR_FLAGS: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

/// Reads documents through the real disk.
pub struct StdDocs;

/// The entry names of an open directory, without `.` and `..`. Names that are not UTF-8 are skipped.
fn names(dir: &OwnedFd) -> Result<Vec<String>, Errno> {
    let entries = Dir::read_from(dir)?;
    Ok(entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().to_str().ok().map(str::to_owned))
        .filter(|n| n != "." && n != "..")
        .collect())
}

/// The folder handle under the root. A symlink, a file or a missing entry gives `None`.
fn open_folder(root: &OwnedFd, name: &str) -> Option<OwnedFd> {
    openat(root, name, DIR_FLAGS, Mode::empty()).ok()
}

fn open_root(root: &str) -> Result<Option<OwnedFd>, AppError> {
    match openat(CWD, root, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()) {
        Ok(fd) => Ok(Some(fd)),
        Err(Errno::NOENT | Errno::NOTDIR) => Ok(None),
        Err(_) => Err(AppError::Runtime),
    }
}

/// The stat nanosecond field is `u64` on Linux and `i64` on macOS. An out-of-range value gives 0.
fn nanos<T: TryInto<i64>>(value: T) -> i64 {
    value.try_into().unwrap_or(0)
}

/// The modified time of a regular file in nanoseconds. A link, a directory or a device gives `None`.
fn regular_mtime(dir: &OwnedFd, name: &str) -> Option<i64> {
    let st = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
    (FileType::from_raw_mode(st.st_mode) == FileType::RegularFile)
        .then(|| st.st_mtime.saturating_mul(1_000_000_000).saturating_add(nanos(st.st_mtime_nsec)))
}

fn folder_docs(root: &str, folder: &str, dir: &OwnedFd) -> Vec<DocMeta> {
    let base = clean_path(&format!("{root}/{folder}"));
    names(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| is_doc_file(n))
        .filter_map(|n| {
            let modified_ns = regular_mtime(dir, &n)?;
            Some(DocMeta {
                folder: base.clone(),
                folder_name: folder.to_owned(),
                path: format!("{base}/{n}"),
                file_name: n,
                modified_ns,
            })
        })
        .collect()
}

impl DocSource for StdDocs {
    fn list(&self, root: &str) -> Result<Vec<DocMeta>, AppError> {
        let Some(root_fd) = open_root(root)? else { return Ok(Vec::new()) };
        // no-mut: sorted in place below
        let mut docs: Vec<DocMeta> = names(&root_fd)
            .map_err(|_| AppError::Runtime)?
            .into_iter()
            .filter(|n| is_doc_folder(n))
            .filter_map(|n| open_folder(&root_fd, &n).map(|dir| folder_docs(root, &n, &dir)))
            .flatten()
            .collect();
        docs.sort_by(|a, b| a.path.cmp(&b.path)); // no-mut: sort in place
        Ok(docs)
    }

    fn read(&self, root: &str, doc: &DocMeta) -> Option<String> {
        let root_fd = open_root(root).ok()??;
        let dir = open_folder(&root_fd, &doc.folder_name)?;
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = File::from(openat(&dir, doc.file_name.as_str(), flags, Mode::empty()).ok()?);
        if !file.metadata().ok()?.file_type().is_file() {
            return None;
        }
        let mut bytes = Vec::new(); // no-mut: read_to_end needs &mut
        file.take(DOC_MAX_BYTES as u64).read_to_end(&mut bytes).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}
