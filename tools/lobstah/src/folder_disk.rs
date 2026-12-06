//! The `std::fs` side of the task folder features. It never recurses and never follows a leaf symlink.
//! Its only delete is a stale regular `task.md.lobstah-tmp` beside `task.md`, in `replace`.
//! `move_dir` is in `folder_move`: one no-replace rename through directory handles. It copies and deletes nothing.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use crate::folder_move;
use lobstah_core::taskmd::MAX_READ_BYTES;
use lobstah_tasks::{AppError, FolderDisk, MoveFail, MoveReq, Probe};
use rustix::fs::OFlags;

/// The directory mode, as the Go original.
const DIR_MODE: u32 = 0o755;
/// The `task.md` mode, as the Go original.
const FILE_MODE: u32 = 0o644;

/// Writes through the real disk. `home` is refused as a tasks root.
pub struct StdDisk {
    home: Option<String>,
}

impl StdDisk {
    pub fn new(home: Option<String>) -> Self {
        Self { home }
    }
}

/// Writes the text and flushes it to disk, so a crash cannot leave a partial file that is then adopted.
fn write_all(file: &mut File, text: &str) -> Result<(), AppError> {
    file.write_all(text.as_bytes()).map_err(|_| AppError::Runtime)?;
    file.sync_all().map_err(|_| AppError::Runtime)
}

/// Makes the temp file with `create_new`.
fn open_temp(temp: &str, mode: u32) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).mode(mode).open(temp)
}

/// True only for a regular file named `task.md.lobstah-tmp` that sits beside a file named `task.md`.
fn stale_temp(file: &str, temp: &str) -> bool {
    let (file, temp) = (Path::new(file), Path::new(temp));
    file.file_name().is_some_and(|n| n == "task.md")
        && temp.file_name().is_some_and(|n| n == "task.md.lobstah-tmp")
        && file.parent() == temp.parent()
        && fs::symlink_metadata(temp).is_ok_and(|m| m.file_type().is_file())
}

impl StdDisk {
    /// The device and inode of the canonical root, from the same `metadata` call that proves it is usable.
    fn usable_root(&self, root: &str) -> Option<(u64, u64)> {
        let real = fs::canonicalize(root).ok()?;
        let home = self.home.as_deref().and_then(|h| fs::canonicalize(h).ok());
        let meta = fs::metadata(&real).ok()?;
        (Path::new(root).is_absolute()
            && meta.is_dir()
            && real != Path::new("/")
            && home.as_deref() != Some(real.as_path())
            && self.home.as_deref().map(|h| h.trim_end_matches('/')) != Some(root.trim_end_matches('/')))
        .then(|| (meta.dev(), meta.ino()))
    }
}

/// The adapter of the port. `replace` holds the only delete: see the module comment.
impl FolderDisk for StdDisk {
    fn root_usable(&self, root: &str) -> bool {
        self.usable_root(root).is_some()
    }

    fn probe(&self, path: &str) -> Result<Probe, AppError> {
        match fs::symlink_metadata(path) {
            Ok(m) if m.file_type().is_dir() => Ok(Probe::Dir),
            Ok(_) => Ok(Probe::Other),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Probe::Missing),
            Err(_) => Err(AppError::Runtime),
        }
    }

    fn read_task_md(&self, folder: &str) -> Option<String> {
        let file = Path::new(folder).join("task.md");
        // No-follow refuses a symlink at the open. Non-blocking lets a FIFO open, and the handle check then refuses it.
        let flags = i32::try_from((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits()).ok()?;
        let handle = OpenOptions::new().read(true).custom_flags(flags).open(&file).ok()?;
        if !handle.metadata().ok()?.file_type().is_file() {
            return None;
        }
        let mut text = String::new(); // no-mut: read_to_string needs &mut
        handle.take(MAX_READ_BYTES as u64 + 1).read_to_string(&mut text).ok()?;
        (text.len() <= MAX_READ_BYTES).then_some(text)
    }

    fn make_dir(&self, path: &str) -> Result<(), AppError> {
        DirBuilder::new().recursive(false).mode(DIR_MODE).create(path).map_err(|_| AppError::Runtime)
    }

    fn write_new(&self, file: &str, text: &str) -> Result<(), AppError> {
        let mut f = OpenOptions::new() // no-mut: write_all needs &mut
            .write(true)
            .create_new(true)
            .mode(FILE_MODE)
            .open(file)
            .map_err(|_| AppError::Runtime)?;
        write_all(&mut f, text)
    }

    fn replace(&self, file: &str, text: &str) -> Result<(), AppError> {
        let meta = fs::symlink_metadata(file).map_err(|_| AppError::Runtime)?;
        if !meta.file_type().is_file() {
            return Err(AppError::Runtime);
        }
        let temp = format!("{file}.lobstah-tmp");
        let mode = meta.permissions().mode() & 0o777;
        // no-mut: write_all needs &mut
        let mut f = match open_temp(&temp, mode) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists && stale_temp(file, &temp) => {
                // The only delete in the folder writer: one stale regular temp file, one retry.
                fs::remove_file(&temp).map_err(|_| AppError::Runtime)?;
                open_temp(&temp, mode).map_err(|_| AppError::Runtime)?
            }
            other => other.map_err(|_| AppError::Runtime)?,
        };
        write_all(&mut f, text)?;
        fs::set_permissions(&temp, fs::Permissions::from_mode(mode)).map_err(|_| AppError::Runtime)?;
        fs::rename(&temp, file).map_err(|_| AppError::Runtime)
    }

    fn move_dir(&self, req: &MoveReq, verify: &dyn Fn(&str) -> bool) -> Result<(), MoveFail> {
        let id = self.usable_root(&req.root).ok_or(MoveFail::Root)?;
        folder_move::move_dir(id, req, verify)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_tasks::Parents;
    use std::os::unix::fs::{FileTypeExt, symlink};
    use std::process::Command;

    /// A fresh folder under the project `target` directory. Nothing here touches the real notes folder.
    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/disk-tests")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn disk() -> StdDisk {
        StdDisk::new(None)
    }

    #[test]
    fn a_regular_task_md_is_read_and_a_symlink_task_md_is_not() {
        let dir = scratch("symlink");
        fs::write(dir.join("real.md"), "# T\n").unwrap();
        fs::write(dir.join("task.md"), "# T\n").unwrap();
        assert_eq!(disk().read_task_md(&dir.to_string_lossy()).as_deref(), Some("# T\n"));
        fs::remove_file(dir.join("task.md")).unwrap();
        symlink(dir.join("real.md"), dir.join("task.md")).unwrap();
        assert_eq!(disk().read_task_md(&dir.to_string_lossy()), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fifo_task_md_is_refused_and_the_read_returns() {
        let dir = scratch("fifo");
        assert!(Command::new("mkfifo").arg(dir.join("task.md")).status().unwrap().success());
        assert_eq!(disk().read_task_md(&dir.to_string_lossy()), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_regular_temp_file_is_removed_and_the_edit_succeeds() {
        let dir = scratch("stale");
        let file = dir.join("task.md");
        fs::write(&file, "old\n").unwrap();
        fs::write(dir.join("task.md.lobstah-tmp"), "stale\n").unwrap();
        disk().replace(&file.to_string_lossy(), "new\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "new\n");
        assert!(!dir.join("task.md.lobstah-tmp").exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_symlink_temp_is_kept_and_the_edit_fails() {
        let dir = scratch("stale-link");
        let file = dir.join("task.md");
        fs::write(&file, "old\n").unwrap();
        fs::write(dir.join("target"), "keep\n").unwrap();
        let temp = dir.join("task.md.lobstah-tmp");
        symlink(dir.join("target"), &temp).unwrap();
        assert!(disk().replace(&file.to_string_lossy(), "new\n").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");
        assert_eq!(fs::read_link(&temp).unwrap(), dir.join("target"));
        assert_eq!(fs::read_to_string(dir.join("target")).unwrap(), "keep\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_directory_temp_is_kept_and_the_edit_fails() {
        let dir = scratch("stale-dir");
        let file = dir.join("task.md");
        fs::write(&file, "old\n").unwrap();
        fs::create_dir(dir.join("task.md.lobstah-tmp")).unwrap();
        assert!(disk().replace(&file.to_string_lossy(), "new\n").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");
        assert!(dir.join("task.md.lobstah-tmp").is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_fifo_temp_is_kept_and_the_edit_fails() {
        let dir = scratch("stale-fifo");
        let file = dir.join("task.md");
        fs::write(&file, "old\n").unwrap();
        let temp = dir.join("task.md.lobstah-tmp");
        assert!(Command::new("mkfifo").arg(&temp).status().unwrap().success());
        assert!(disk().replace(&file.to_string_lossy(), "new\n").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");
        assert!(fs::symlink_metadata(&temp).unwrap().file_type().is_fifo());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_delete_rule_does_not_apply_to_another_file_name() {
        let dir = scratch("stale-other");
        let file = dir.join("notes.md");
        fs::write(&file, "old\n").unwrap();
        fs::write(dir.join("notes.md.lobstah-tmp"), "stale\n").unwrap();
        assert!(disk().replace(&file.to_string_lossy(), "new\n").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");
        assert_eq!(fs::read_to_string(dir.join("notes.md.lobstah-tmp")).unwrap(), "stale\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_and_write_new_leave_the_new_bytes_and_no_temp_file() {
        let dir = scratch("write");
        let file = dir.join("task.md");
        disk().write_new(&file.to_string_lossy(), "one\n").unwrap();
        assert!(disk().write_new(&file.to_string_lossy(), "two\n").is_err());
        disk().replace(&file.to_string_lossy(), "three\n").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "three\n");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    fn req(root: &Path, from: &[&str], to: &[&str], parents: Parents) -> MoveReq {
        let v = |p: &[&str]| p.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        MoveReq {
            root: root.to_string_lossy().into_owned(),
            from: v(from),
            name: "a".into(),
            to: v(to),
            to_name: "a".into(),
            parents,
        }
    }

    fn task_dir(root: &Path) {
        fs::create_dir_all(root.join("a")).unwrap();
        fs::write(root.join("a/task.md"), "# T\n\nTask: abc123\nStatus: open\n").unwrap();
    }

    fn mv(r: &MoveReq) -> Result<(), MoveFail> {
        disk().move_dir(r, &|t| t.contains("Task: abc123"))
    }

    #[test]
    fn a_folder_moves_once_and_makes_only_missing_parents() {
        let dir = scratch("mv-ok");
        task_dir(&dir);
        mv(&req(&dir, &[], &["x", "y"], Parents::Create)).unwrap();
        assert!(dir.join("x/y/a/task.md").is_file() && !dir.join("a").exists());
        mv(&req(&dir, &["x", "y"], &[], Parents::Existing)).unwrap();
        assert!(dir.join("a/task.md").is_file() && dir.join("x/y").is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_taken_target_a_failed_proof_and_a_missing_source_change_nothing() {
        let dir = scratch("mv-stay");
        task_dir(&dir);
        fs::create_dir_all(dir.join("x/a")).unwrap();
        fs::write(dir.join("x/a/keep"), "k").unwrap();
        assert_eq!(mv(&req(&dir, &[], &["x"], Parents::Create)), Err(MoveFail::Clash));
        assert_eq!(fs::read_to_string(dir.join("x/a/keep")).unwrap(), "k");
        assert!(dir.join("a/task.md").is_file());
        assert_eq!(disk().move_dir(&req(&dir, &[], &["x"], Parents::Create), &|_| false), Err(MoveFail::Source));
        let mut other = req(&dir, &[], &["x"], Parents::Create); // no-mut: only the name differs
        other.name = "none".into();
        assert_eq!(mv(&other), Err(MoveFail::Missing));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_symlink_source_or_part_is_refused_and_nothing_is_made_outside() {
        let dir = scratch("mv-link");
        let out = scratch("mv-out");
        task_dir(&dir);
        symlink(&out, dir.join("lnk")).unwrap();
        assert_eq!(mv(&req(&dir, &[], &["lnk", "z"], Parents::Create)), Err(MoveFail::Parent));
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        fs::rename(dir.join("a"), out.join("real")).unwrap();
        symlink(out.join("real"), dir.join("a")).unwrap();
        assert_eq!(mv(&req(&dir, &[], &["x"], Parents::Create)), Err(MoveFail::Source));
        assert!(!dir.join("x").exists() && out.join("real/task.md").is_file());
        let _ = (fs::remove_dir_all(&dir), fs::remove_dir_all(&out));
    }

    #[test]
    fn a_bad_part_name_and_an_unusable_root_are_refused() {
        let dir = scratch("mv-bad");
        task_dir(&dir);
        assert_eq!(mv(&req(&dir, &[], &["..", "x"], Parents::Create)), Err(MoveFail::Parent));
        assert_eq!(mv(&req(&dir.join("nope"), &[], &["x"], Parents::Create)), Err(MoveFail::Root));
        assert_eq!(mv(&req(Path::new("/"), &[], &["x"], Parents::Create)), Err(MoveFail::Root));
        assert!(dir.join("a/task.md").is_file());
        let _ = fs::remove_dir_all(&dir);
    }
}
