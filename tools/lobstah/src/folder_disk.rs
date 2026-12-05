//! The `std::fs` side of the task folder features. It never deletes, never recurses and never follows a leaf symlink.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use lobstah_core::taskmd::MAX_READ_BYTES;
use lobstah_tasks::{AppError, FolderDisk, Probe};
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

impl FolderDisk for StdDisk {
    fn root_usable(&self, root: &str) -> bool {
        let Ok(real) = fs::canonicalize(root) else { return false };
        let home = self.home.as_deref().and_then(|h| fs::canonicalize(h).ok());
        Path::new(root).is_absolute()
            && fs::metadata(&real).is_ok_and(|m| m.is_dir())
            && real != Path::new("/")
            && home.as_deref() != Some(real.as_path())
            && self.home.as_deref().map(|h| h.trim_end_matches('/')) != Some(root.trim_end_matches('/'))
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
        let mut f = OpenOptions::new() // no-mut: write_all needs &mut
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temp)
            .map_err(|_| AppError::Runtime)?;
        write_all(&mut f, text)?;
        fs::set_permissions(&temp, fs::Permissions::from_mode(mode)).map_err(|_| AppError::Runtime)?;
        fs::rename(&temp, file).map_err(|_| AppError::Runtime)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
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
    fn a_stale_temp_file_makes_replace_fail_and_changes_nothing() {
        let dir = scratch("stale");
        let file = dir.join("task.md");
        fs::write(&file, "old\n").unwrap();
        fs::write(dir.join("task.md.lobstah-tmp"), "stale\n").unwrap();
        assert!(disk().replace(&file.to_string_lossy(), "new\n").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");
        assert_eq!(fs::read_to_string(dir.join("task.md.lobstah-tmp")).unwrap(), "stale\n");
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
}
