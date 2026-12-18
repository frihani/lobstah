//! The token file write of the Telegram step. It runs only after the local `y`, so no copy of the secret waits on disk.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

/// Creates the token directory (0700), then the file through a new temp name (0600 at open) and a rename.
/// A failure after the temp file exists removes it.
///
/// # Errors
///
/// Fails when the directory or the file cannot be written. The error text never holds the secret.
pub fn write_token(tpath: &Path, secret: &str) -> io::Result<()> {
    let dir = tpath.parent().unwrap_or(Path::new("."));
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let temp = dir.join(format!(".telegram.token.setup{}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?; // no-mut: write_all needs &mut
        file.write_all(secret.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temp, tpath)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::os::unix::fs::PermissionsExt;

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_directory_is_created_0700_and_the_file_is_0600_with_no_temp_left() {
        let dir = TestDir::new();
        let file = dir.0.join("sub").join("token");
        write_token(&file, "fake-secret").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "fake-secret\n");
        assert_eq!((mode(&file), mode(&dir.0.join("sub"))), (0o600, 0o700));
        assert_eq!(fs::read_dir(dir.0.join("sub")).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_rename_removes_the_temp_file() {
        let dir = TestDir::new();
        let file = dir.0.join("token");
        fs::create_dir(&file).unwrap();
        assert!(write_token(&file, "fake-secret").is_err());
        let names: Vec<_> = fs::read_dir(&dir.0).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["token"]);
    }
}
