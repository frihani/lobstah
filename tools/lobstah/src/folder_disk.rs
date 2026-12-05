//! The `std::fs` side of the task folder features. It never deletes, never recurses and never follows a leaf symlink.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use lobstah_core::taskmd::MAX_READ_BYTES;
use lobstah_tasks::{AppError, FolderDisk, Probe};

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

fn write_all(file: &mut File, text: &str) -> Result<(), AppError> {
    file.write_all(text.as_bytes()).map_err(|_| AppError::Runtime)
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
        let meta = fs::symlink_metadata(&file).ok()?;
        if !meta.file_type().is_file() {
            return None;
        }
        let mut text = String::new(); // no-mut: read_to_string needs &mut
        File::open(&file).ok()?.take(MAX_READ_BYTES as u64 + 1).read_to_string(&mut text).ok()?;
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
