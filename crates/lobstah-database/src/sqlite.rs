//! The SQLite task store. One connection behind a mutex. The daemon is the only writer.

use std::fmt;
use std::fs::{self, OpenOptions, Permissions};
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use lobstah_core::ids::{ClaudeSessionId, IdError, RuntimeId, SessionName, ShortId, TaskId};
use lobstah_core::state::{Recovery, Runtime, Turn};
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, RuntimeInfo, TaskRecord, TaskStore};
use rusqlite::{Connection, Row, params};

/// Forward-only migrations. Entry `n` takes the schema from version `n` to `n + 1`.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE tasks (
        id TEXT PRIMARY KEY,
        short_id TEXT NOT NULL,
        title TEXT NOT NULL,
        slug TEXT NOT NULL,
        origin TEXT NOT NULL,
        cwd TEXT NOT NULL,
        lifecycle TEXT NOT NULL,
        runtime TEXT NOT NULL,
        turn TEXT NOT NULL,
        claude_session_id TEXT NOT NULL,
        tmux_session TEXT NOT NULL UNIQUE,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    ) STRICT;
    CREATE INDEX tasks_short_id ON tasks (short_id);",
    // The turn starts as NEW, as the spec names it. Rows written before this slice hold NONE.
    "ALTER TABLE tasks ADD COLUMN runtime_id TEXT NOT NULL DEFAULT '';
    UPDATE tasks SET turn = 'NEW' WHERE turn = 'NONE';",
    // Empty text means not done. Rows already done get their last update time.
    "ALTER TABLE tasks ADD COLUMN completed_at TEXT NOT NULL DEFAULT '';
    UPDATE tasks SET completed_at = updated_at WHERE lifecycle = 'DONE';",
    // Recovery state after a restart, and whether Claude ever started under the task's session id.
    // A LIVE runtime or a turn past NEW proves Claude started.
    "ALTER TABLE tasks ADD COLUMN recovery TEXT NOT NULL DEFAULT 'NONE';
    ALTER TABLE tasks ADD COLUMN claude_started INTEGER NOT NULL DEFAULT 0;
    UPDATE tasks SET claude_started = 1 WHERE runtime = 'LIVE' OR turn <> 'NEW';",
    // The extra Claude arguments from create. Each is stored after a unit separator. Empty text is no arguments.
    "ALTER TABLE tasks ADD COLUMN launch_args TEXT NOT NULL DEFAULT '';",
];

/// The ownership mark in `PRAGMA application_id`: the ASCII bytes of `LBSR`.
const APPLICATION_ID: i64 = 0x4C42_5352;

const COLUMNS: &str = "id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, \
                       claude_session_id, tmux_session, created_at, updated_at, runtime_id, completed_at, recovery, claude_started, launch_args";

/// Why the database could not be opened.
#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// The database file could not be created with mode 0600.
    Io(std::io::Error),
    /// The file is not empty and was not made by this program. The text is its file name.
    NotOurs(String),
    /// The file was written by a newer version of the program.
    TooNew {
        found: usize,
        known: usize,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "database error: {e}"),
            Self::Io(e) => write!(f, "database file error: {e}"),
            Self::NotOurs(name) => write!(f, "this file is not a lobstah database: {name}"),
            Self::TooNew { found, known } => {
                write!(f, "the database has schema version {found}, but this program knows up to {known}")
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

/// Creates the file with mode 0600 first. SQLite gives the `-wal` and `-shm` files the same mode.
fn create_private(path: &Path) -> std::io::Result<()> {
    OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))
}

fn version(conn: &Connection) -> Result<usize, StoreError> {
    let v: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok(usize::try_from(v).unwrap_or(usize::MAX))
}

/// The size of the SQLite file header.
const HEADER_LEN: usize = 100;
/// The first 16 bytes of every SQLite database file.
const MAGIC: &[u8; 16] = b"SQLite format 3\0";

/// A big-endian 32-bit header field, or 0 when the header is too short.
fn be32(header: &[u8], at: usize) -> u32 {
    header.get(at..at + 4).and_then(|s| <[u8; 4]>::try_from(s).ok()).map_or(0, u32::from_be_bytes)
}

/// Pure rule: accept an empty file, our application id, or a SQLite header with no schema yet.
///
/// Header fields: schema cookie at byte 40, user version at 60, application id at 68.
fn header_is_ours(header: &[u8]) -> bool {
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
fn check_owner(path: &Path) -> Result<(), StoreError> {
    let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    // no-mut: read_to_end needs a mutable reader
    let mut head = fs::File::open(path).map_err(StoreError::Io)?.take(HEADER_LEN as u64);
    // no-mut: read_to_end fills the buffer
    let mut header = Vec::with_capacity(HEADER_LEN);
    head.read_to_end(&mut header).map_err(StoreError::Io)?;
    if header_is_ours(&header) { Ok(()) } else { Err(StoreError::NotOurs(name)) }
}

/// Second check, on the open connection: a header can lag behind a write-ahead log.
fn check_owner_open(conn: &Connection, path: &Path) -> Result<(), StoreError> {
    let id: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let objects: i64 = conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))?;
    if id == APPLICATION_ID || (id == 0 && objects == 0) {
        Ok(())
    } else {
        Err(StoreError::NotOurs(path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())))
    }
}

fn apply(conn: &Connection, to: usize, sql: &str) -> Result<(), StoreError> {
    conn.execute_batch(&format!(
        "BEGIN; {sql}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = {to}; COMMIT;"
    ))
    .map_err(|e| {
        let _ = conn.execute_batch("ROLLBACK");
        StoreError::Sqlite(e)
    })
}

/// Brings the schema to the newest version. Running it again changes nothing.
fn migrate(conn: &Connection) -> Result<(), StoreError> {
    let found = version(conn)?;
    if found > MIGRATIONS.len() {
        return Err(StoreError::TooNew { found, known: MIGRATIONS.len() });
    }
    MIGRATIONS.iter().enumerate().skip(found).try_for_each(|(i, sql)| apply(conn, i + 1, sql))
}

/// Stores tasks in one SQLite file.
pub struct SqliteStore {
    conn: Mutex<Connection>,
}

impl SqliteStore {
    /// Opens or creates the database at `path` and migrates it.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be opened, is not empty and not ours, or has a newer schema than
    /// this program knows. A refused file is left as it was.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if path.exists() {
            check_owner(path)?;
        }
        create_private(path).map_err(StoreError::Io)?;
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_millis(5000))?;
        check_owner_open(&conn, path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&conn)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// The schema version stored in the file.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read.
    pub fn schema_version(&self) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        version(&conn).map_err(|_| AppError::Storage)
    }
}

/// Reads a column and checks it. A stored value that fails the check is an error, like an unknown state name.
fn parsed<T>(r: &Row<'_>, at: usize, parse: fn(&str) -> Result<T, IdError>) -> rusqlite::Result<T> {
    parse(&r.get::<_, String>(at)?).map_err(|_| rusqlite::Error::InvalidQuery)
}

/// Rows from before the runtime id existed hold an empty text, which means no runtime id.
fn runtime_id(r: &Row<'_>) -> rusqlite::Result<Option<RuntimeId>> {
    let raw: String = r.get(13)?;
    if raw.is_empty() { Ok(None) } else { RuntimeId::parse(&raw).map(Some).map_err(|_| rusqlite::Error::InvalidQuery) }
}

/// Empty text means the task is not done.
fn completed_at(r: &Row<'_>) -> rusqlite::Result<Option<String>> {
    let raw: String = r.get(14)?;
    Ok(if raw.is_empty() { None } else { Some(raw) })
}

/// Each argument follows one unit separator, so an empty list and a list of one empty argument differ.
fn encode_args(args: &[String]) -> String {
    args.iter().flat_map(|a| ["\u{1f}", a.as_str()]).collect()
}

fn decode_args(raw: &str) -> Vec<String> {
    raw.split('\u{1f}').skip(1).map(str::to_owned).collect()
}

fn row_to_task(r: &Row<'_>) -> rusqlite::Result<TaskRecord> {
    let lifecycle: String = r.get(6)?;
    let runtime: String = r.get(7)?;
    let turn: String = r.get(8)?;
    let recovery: String = r.get(15)?;
    Ok(TaskRecord {
        id: parsed(r, 0, TaskId::parse)?,
        short_id: parsed(r, 1, ShortId::parse)?,
        title: r.get(2)?,
        slug: r.get(3)?,
        origin: r.get(4)?,
        cwd: r.get(5)?,
        lifecycle: Lifecycle::parse(&lifecycle).ok_or(rusqlite::Error::InvalidQuery)?,
        runtime: Runtime::parse(&runtime).ok_or(rusqlite::Error::InvalidQuery)?,
        turn: Turn::parse(&turn).ok_or(rusqlite::Error::InvalidQuery)?,
        claude_session_id: parsed(r, 9, ClaudeSessionId::parse)?,
        tmux_session: parsed(r, 10, SessionName::parse)?,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
        runtime_id: runtime_id(r)?,
        completed_at: completed_at(r)?,
        recovery: Recovery::parse(&recovery).ok_or(rusqlite::Error::InvalidQuery)?,
        claude_started: r.get::<_, i64>(16)? != 0,
        launch_args: decode_args(&r.get::<_, String>(17)?),
    })
}

/// The one insert statement. The daemon and the import both use it.
fn insert_row(conn: &Connection, t: &TaskRecord) -> rusqlite::Result<usize> {
    let sql = format!(
        "INSERT INTO tasks ({COLUMNS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)"
    );
    conn.execute(
        &sql,
        params![
            t.id.as_str(),
            t.short_id.as_str(),
            t.title,
            t.slug,
            t.origin,
            t.cwd,
            t.lifecycle.as_str(),
            t.runtime.as_str(),
            t.turn.as_str(),
            t.claude_session_id.as_str(),
            t.tmux_session.as_str(),
            t.created_at,
            t.updated_at,
            t.runtime_id.as_ref().map_or("", RuntimeId::as_str),
            t.completed_at.as_deref().unwrap_or(""),
            t.recovery.as_str(),
            i64::from(t.claude_started),
            encode_args(&t.launch_args)
        ],
    )
}

impl TaskStore for SqliteStore {
    fn insert(&self, t: &TaskRecord) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        insert_row(&conn, t).map(|_| ()).map_err(|_| AppError::Storage)
    }

    fn list(&self) -> Result<Vec<TaskRecord>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!("SELECT {COLUMNS} FROM tasks ORDER BY created_at, rowid");
        let rows =
            conn.prepare(&sql).and_then(|mut stmt| stmt.query_map([], row_to_task)?.collect::<Result<Vec<_>, _>>()); // no-mut: query_map needs &mut Statement
        rows.map_err(|_| AppError::Storage)
    }

    fn set_title(&self, id: &TaskId, title: &str, updated_at: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute(
                "UPDATE tasks SET title = ?1, updated_at = ?2 WHERE id = ?3",
                params![title, updated_at, id.as_str()],
            )
            .map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    fn set_lifecycle(&self, id: &TaskId, lifecycle: Lifecycle, updated_at: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute(
                "UPDATE tasks SET lifecycle = ?1, updated_at = ?2, \
                 completed_at = CASE WHEN ?1 = 'OPEN' THEN '' ELSE completed_at END WHERE id = ?3",
                params![lifecycle.as_str(), updated_at, id.as_str()],
            )
            .map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    fn set_states(&self, id: &TaskId, runtime: Runtime, turn: Turn, updated_at: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute(
                "UPDATE tasks SET runtime = ?1, turn = ?2, updated_at = ?3 WHERE id = ?4",
                params![runtime.as_str(), turn.as_str(), updated_at, id.as_str()],
            )
            .map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    fn set_ended(
        &self,
        id: &TaskId,
        lifecycle: Lifecycle,
        runtime: Runtime,
        turn: Turn,
        updated_at: &str,
    ) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute(
                "UPDATE tasks SET lifecycle = ?1, runtime = ?2, turn = ?3, updated_at = ?4, \
                 completed_at = CASE WHEN ?1 = 'DONE' THEN ?4 ELSE completed_at END WHERE id = ?5",
                params![lifecycle.as_str(), runtime.as_str(), turn.as_str(), updated_at, id.as_str()],
            )
            .map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    fn set_runtime(&self, id: &TaskId, info: &RuntimeInfo, updated_at: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute(
                "UPDATE tasks SET runtime_id = ?1, runtime = ?2, recovery = ?3, claude_started = ?4, \
                 updated_at = ?5 WHERE id = ?6",
                params![
                    info.runtime_id.as_ref().map_or("", RuntimeId::as_str),
                    info.runtime.as_str(),
                    info.recovery.as_str(),
                    i64::from(info.claude_started),
                    updated_at,
                    id.as_str()
                ],
            )
            .map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    fn delete(&self, id: &TaskId) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed =
            conn.execute("DELETE FROM tasks WHERE id = ?1", params![id.as_str()]).map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }
}

mod import;
pub use import::{HISTORY_TABLES, HistoryTable, Imported};

#[cfg(test)]
mod tests;
