//! The search index file `search.db`. It is derived data in its own file, so an index write never takes the
//! write lock of the task database that hooks need. Its own schema version is `PRAGMA user_version`.
//!
//! An unknown version or a file that is not a database is recreated. Only the index file is touched.
//! A symlink, a non-regular file, or a database of another program is refused and left alone.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, ErrorCode};

use super::StoreError;
use super::owner::create_private;

/// The schema version of the index file. The creation step below makes it.
const INDEX_VERSION: u32 = 1;

/// The ownership mark of the index file in `PRAGMA application_id`: the ASCII bytes of `LBSI`.
/// The task database uses `LBSR`.
const INDEX_APPLICATION_ID: i64 = 0x4C42_5349;

/// Drops the four index tables, if present, then creates them. The index starts empty.
const INDEX_SCHEMA: &str = "DROP TABLE IF EXISTS search_index;
    DROP TABLE IF EXISTS search_turns;
    DROP TABLE IF EXISTS search_files;
    DROP TABLE IF EXISTS search_state;
    CREATE VIRTUAL TABLE search_index USING fts5(
        title, body, kind UNINDEXED, lineage UNINDEXED, weight UNINDEXED, path UNINDEXED, stamp UNINDEXED,
        tokenize = 'porter unicode61'
    );
    CREATE TABLE search_turns (turn_id INTEGER PRIMARY KEY) STRICT;
    CREATE TABLE search_files (path TEXT PRIMARY KEY, modified_ns INTEGER NOT NULL) STRICT;
    CREATE TABLE search_state (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        written_at TEXT NOT NULL,
        row_count INTEGER NOT NULL
    ) STRICT;";

/// The search index in one SQLite file. One connection behind a mutex.
pub struct SearchDb {
    pub(super) conn: Mutex<Connection>,
}

fn recreate(conn: &Connection) -> Result<(), StoreError> {
    let sql = format!(
        "BEGIN IMMEDIATE; {INDEX_SCHEMA}\nPRAGMA application_id = {INDEX_APPLICATION_ID}; PRAGMA user_version = {INDEX_VERSION}; COMMIT;"
    );
    conn.execute_batch(&sql).map_err(|e| {
        let _ = conn.execute_batch("ROLLBACK");
        StoreError::Sqlite(e)
    })
}

/// Refuses a symlink or a non-regular file. A missing path is fine.
fn check_path(path: &Path) -> Result<(), StoreError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_file() => Ok(()),
        Ok(_) => {
            Err(StoreError::Io(io::Error::new(io::ErrorKind::InvalidInput, "the index path is not a regular file")))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(StoreError::Io(e)),
    }
}

fn open_once(path: &Path) -> Result<SearchDb, StoreError> {
    check_path(path)?;
    create_private(path).map_err(StoreError::Io)?;
    let conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_millis(5000))?;
    // This check runs before the WAL switch, which writes the file header.
    let id: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let objects: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
    if id != INDEX_APPLICATION_ID && objects > 0 {
        let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        return Err(StoreError::NotOurs(name));
    }
    conn.pragma_update(None, "journal_mode", "WAL")?;
    let found: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if id != INDEX_APPLICATION_ID || found != INDEX_VERSION {
        recreate(&conn)?;
    }
    Ok(SearchDb { conn: Mutex::new(conn) })
}

/// Removes the index file and its side files. Failures are ignored: the next open reports them.
fn remove_index_files(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = OsString::from(path.as_os_str()); // no-mut: the suffix is appended
        name.push(suffix);
        let _ = fs::remove_file(name);
    }
}

impl SearchDb {
    /// Opens or creates the index file at `path` with mode 0600 in WAL mode.
    /// A missing file, a file with another schema version and a file that is not a database all give an empty index.
    /// A symlink, a non-regular file, or a database with tables and another application id is an error.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be created or opened.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        match open_once(path) {
            Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(f, _)))
                if matches!(f.code, ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) =>
            {
                remove_index_files(path);
                open_once(path)
            }
            other => other,
        }
    }
}
