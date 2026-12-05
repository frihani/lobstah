//! Ownership checks of the database file: who made it, read from plain file bytes.

use std::fs::{self, OpenOptions, Permissions};
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use rusqlite::Connection;

use super::{APPLICATION_ID, StoreError};

/// Creates the file with mode 0600 first. SQLite gives the `-wal` and `-shm` files the same mode.
pub(super) fn create_private(path: &Path) -> std::io::Result<()> {
    OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))
}

/// The size of the SQLite file header.
const HEADER_LEN: usize = 100;
/// The first 16 bytes of every SQLite database file.
pub(super) const MAGIC: &[u8; 16] = b"SQLite format 3\0";

/// A big-endian 32-bit header field, or 0 when the header is too short.
fn be32(header: &[u8], at: usize) -> u32 {
    header.get(at..at + 4).and_then(|s| <[u8; 4]>::try_from(s).ok()).map_or(0, u32::from_be_bytes)
}

/// Pure rule: accept an empty file, our application id, or a SQLite header with no schema yet.
///
/// Header fields: schema cookie at byte 40, user version at 60, application id at 68.
pub(super) fn header_is_ours(header: &[u8]) -> bool {
    if header.is_empty() {
        return true;
    }
    if header.len() < HEADER_LEN || header.get(..MAGIC.len()) != Some(MAGIC.as_slice()) {
        return false;
    }
    let id = i64::from(be32(header, 68));
    id == APPLICATION_ID || (id == 0 && be32(header, 60) == 0 && be32(header, 40) == 0)
}

/// Decides ownership from the file header, with plain file reads only.
///
/// A SQLite connection is not used here. Even a read-only one writes side files next to a
/// database in WAL mode.
pub(super) fn check_owner(path: &Path) -> Result<(), StoreError> {
    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    // no-mut: read_to_end needs a mutable reader
    let mut head = fs::File::open(path).map_err(StoreError::Io)?.take(HEADER_LEN as u64);
    // no-mut: read_to_end fills the buffer
    let mut header = Vec::with_capacity(HEADER_LEN);
    head.read_to_end(&mut header).map_err(StoreError::Io)?;
    if header_is_ours(&header) { Ok(()) } else { Err(StoreError::NotOurs(name)) }
}

/// Second check, on the open connection: a header can lag behind a write-ahead log.
pub(super) fn check_owner_open(conn: &Connection, path: &Path) -> Result<(), StoreError> {
    let id: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let objects: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
    if id == APPLICATION_ID || (id == 0 && objects == 0) {
        Ok(())
    } else {
        Err(StoreError::NotOurs(path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())))
    }
}
