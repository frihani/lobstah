//! The SQLite task store. One connection behind a mutex. The daemon is the only writer.

use std::fmt;
use std::fs::{self, OpenOptions, Permissions};
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use lobstah_app::{AppError, RuntimeInfo, TaskRecord, TaskStore};
use lobstah_domain::ids::{ClaudeSessionId, IdError, RuntimeId, SessionName, ShortId, TaskId};
use lobstah_domain::state::{Recovery, Runtime, Turn};
use lobstah_domain::task::Lifecycle;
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
];

/// The ownership mark in `PRAGMA application_id`: the ASCII bytes of `LBSR`.
const APPLICATION_ID: i64 = 0x4C42_5352;

const COLUMNS: &str = "id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, \
                       claude_session_id, tmux_session, created_at, updated_at, runtime_id, completed_at, recovery, claude_started";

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
    })
}

impl TaskStore for SqliteStore {
    fn insert(&self, t: &TaskRecord) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "INSERT INTO tasks ({COLUMNS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)"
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
                i64::from(t.claude_started)
            ],
        )
        .map(|_| ())
        .map_err(|_| AppError::Storage)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A test directory that is removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn db(&self) -> PathBuf {
            self.0.join("state.db")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch() -> Scratch {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!("db-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst));
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(name);
        fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn tid(n: u8) -> TaskId {
        TaskId::from_bytes([n; 16])
    }

    fn task(n: u8, title: &str) -> TaskRecord {
        let id = tid(n);
        TaskRecord {
            short_id: id.short_id(),
            tmux_session: SessionName::parse(&format!("lb-{}", id.short_id())).unwrap(),
            id,
            title: title.to_owned(),
            slug: "s".to_owned(),
            origin: "desktop".to_owned(),
            cwd: "/w".to_owned(),
            lifecycle: Lifecycle::Open,
            runtime: Runtime::Starting,
            turn: Turn::New,
            runtime_id: Some(RuntimeId::from_bytes([n; 16])),
            recovery: Recovery::None,
            claude_started: false,
            claude_session_id: ClaudeSessionId::from_bytes([n; 16]),
            created_at: "2030-01-01T00:00:00Z".to_owned(),
            updated_at: "2030-01-01T00:00:00Z".to_owned(),
            completed_at: None,
        }
    }

    #[test]
    fn a_fresh_database_reaches_the_current_version() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
        assert_eq!(store.list().unwrap(), vec![]);
    }

    #[test]
    fn opening_twice_changes_nothing() {
        let dir = scratch();
        let path = dir.db();
        SqliteStore::open(&path).unwrap().insert(&task(1, "one")).unwrap();
        let again = SqliteStore::open(&path).unwrap();
        assert_eq!(again.schema_version().unwrap(), MIGRATIONS.len());
        assert_eq!(again.list().unwrap().len(), 1);
    }

    #[test]
    fn a_newer_schema_is_refused() {
        let dir = scratch();
        let path = dir.db();
        drop(SqliteStore::open(&path).unwrap());
        Connection::open(&path).unwrap().execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(matches!(SqliteStore::open(&path), Err(StoreError::TooNew { found: 99, .. })));
    }

    fn app_id(path: &Path) -> i64 {
        let conn = Connection::open(path).unwrap();
        conn.query_row("PRAGMA application_id", [], |r| r.get(0)).unwrap()
    }

    /// Length, mtime, mode and bytes of a file.
    fn fingerprint(path: &Path) -> (u64, std::time::SystemTime, u32, Vec<u8>) {
        let meta = fs::metadata(path).unwrap();
        (meta.len(), meta.modified().unwrap(), meta.permissions().mode() & 0o777, fs::read(path).unwrap())
    }

    fn refused_and_unchanged(path: &Path) {
        fs::set_permissions(path, Permissions::from_mode(0o644)).unwrap();
        let before = fingerprint(path);
        let got = SqliteStore::open(path);
        assert!(matches!(&got, Err(StoreError::NotOurs(n)) if n == "state.db"), "{:?}", got.err());
        assert_eq!(fingerprint(path), before);
        assert_eq!(before.2, 0o644);
        let dir = path.parent().unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1, "no side files");
    }

    #[test]
    fn a_new_database_carries_the_application_id_and_version() {
        let dir = scratch();
        drop(SqliteStore::open(&dir.db()).unwrap());
        assert_eq!(app_id(&dir.db()), APPLICATION_ID);
        let again = SqliteStore::open(&dir.db()).unwrap();
        assert_eq!(again.schema_version().unwrap(), MIGRATIONS.len());
        let err = StoreError::NotOurs("x.db".to_owned()).to_string();
        assert_eq!(err, "this file is not a lobstah database: x.db");
    }

    #[test]
    fn an_empty_existing_file_is_accepted() {
        let dir = scratch();
        fs::write(dir.db(), b"").unwrap();
        let store = SqliteStore::open(&dir.db()).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
        assert_eq!(app_id(&dir.db()), APPLICATION_ID);
    }

    #[test]
    fn a_foreign_table_with_version_zero_is_refused_and_left_alone() {
        let dir = scratch();
        let path = dir.db();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE tasks (x TEXT); INSERT INTO tasks VALUES ('keep')").unwrap();
        drop(conn);
        refused_and_unchanged(&path);
    }

    #[test]
    fn a_foreign_wal_database_is_refused_and_gets_no_side_files() {
        let dir = scratch();
        let path = dir.db();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE other (x TEXT); INSERT INTO other VALUES ('keep')")
            .unwrap();
        drop(conn);
        let side = |ext: &str| PathBuf::from(format!("{}{ext}", path.display()));
        assert!(!side("-wal").exists() && !side("-shm").exists(), "a clean close leaves no side files");
        refused_and_unchanged(&path);
        assert!(!side("-wal").exists() && !side("-shm").exists(), "the ownership check made side files");
    }

    #[test]
    fn the_header_rule_reads_the_right_fields() {
        let blank = |id: u32, version: u32, cookie: u32| {
            let head: Vec<u8> = MAGIC.iter().copied().chain(std::iter::repeat_n(0u8, 84)).collect();
            let put = |h: Vec<u8>, at: usize, v: u32| -> Vec<u8> {
                h.iter()
                    .enumerate()
                    .map(|(i, b)| if (at..at + 4).contains(&i) { v.to_be_bytes()[i - at] } else { *b })
                    .collect()
            };
            put(put(put(head, 68, id), 60, version), 40, cookie)
        };
        assert!(header_is_ours(&[]));
        assert!(header_is_ours(&blank(0x4C42_5352, 1, 3)));
        assert!(header_is_ours(&blank(0, 0, 0)));
        assert!(!header_is_ours(&blank(0, 0, 1)), "a schema without our id");
        assert!(!header_is_ours(&blank(0, 5, 0)), "a foreign user version");
        assert!(!header_is_ours(&blank(1234, 0, 0)), "another application id");
        assert!(!header_is_ours(b"short"));
        assert!(!header_is_ours(&[7u8; 100]), "not a SQLite file");
    }

    #[test]
    fn a_different_application_id_is_refused_and_left_alone() {
        let dir = scratch();
        let path = dir.db();
        Connection::open(&path).unwrap().execute_batch("PRAGMA application_id = 1234").unwrap();
        refused_and_unchanged(&path);
    }

    #[test]
    fn a_foreign_user_version_is_refused_and_left_alone() {
        let dir = scratch();
        let path = dir.db();
        Connection::open(&path).unwrap().execute_batch("PRAGMA user_version = 5").unwrap();
        refused_and_unchanged(&path);
    }

    #[test]
    fn a_file_that_is_not_sqlite_is_refused_and_left_alone() {
        let dir = scratch();
        let path = dir.db();
        let noise: Vec<u8> =
            (0_u32..4096).map(|i| u8::try_from(i.wrapping_mul(2_654_435_761) >> 24).unwrap_or(7)).collect();
        fs::write(&path, noise).unwrap();
        refused_and_unchanged(&path);
    }

    #[test]
    fn wal_and_foreign_keys_are_on() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        let conn = store.conn.lock().unwrap();
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
        assert_eq!((mode.as_str(), fk), ("wal", 1));
    }

    #[test]
    fn insert_list_and_set_title_round_trip() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        let (a, b) = (task(1, "one"), task(2, "two"));
        store.insert(&a).unwrap();
        store.insert(&b).unwrap();
        assert_eq!(store.list().unwrap(), vec![a, b]);
        store.set_title(&tid(1), "renamed", "2031-01-01T00:00:00Z").unwrap();
        let got = &store.list().unwrap()[0];
        assert_eq!((got.title.as_str(), got.updated_at.as_str()), ("renamed", "2031-01-01T00:00:00Z"));
        assert_eq!(store.set_title(&tid(9), "x", "t"), Err(AppError::NotFound));
    }

    #[test]
    fn set_lifecycle_and_delete_round_trip() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        store.insert(&task(1, "one")).unwrap();
        store.insert(&task(2, "two")).unwrap();
        store.set_lifecycle(&tid(2), Lifecycle::Archived, "2031-01-01T00:00:00Z").unwrap();
        let got = store.list().unwrap();
        assert_eq!((got[0].lifecycle, got[1].lifecycle), (Lifecycle::Open, Lifecycle::Archived));
        assert_eq!(got[1].updated_at, "2031-01-01T00:00:00Z");
        store.delete(&tid(1)).unwrap();
        let left = store.list().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, tid(2));
        assert_eq!(store.delete(&tid(1)), Err(AppError::NotFound));
        assert_eq!(store.set_lifecycle(&tid(9), Lifecycle::Done, "t"), Err(AppError::NotFound));
    }

    #[test]
    fn set_states_round_trips_and_reports_a_missing_id() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        store.insert(&task(1, "one")).unwrap();
        store.set_states(&tid(1), Runtime::Live, Turn::Working, "2031-01-01T00:00:00Z").unwrap();
        let got = &store.list().unwrap()[0];
        assert_eq!(
            (got.runtime, got.turn, got.updated_at.as_str()),
            (Runtime::Live, Turn::Working, "2031-01-01T00:00:00Z")
        );
        assert_eq!(got.runtime_id, Some(RuntimeId::from_bytes([1; 16])));
        assert_eq!(store.set_states(&tid(9), Runtime::None, Turn::New, "t"), Err(AppError::NotFound));
    }

    #[test]
    fn set_ended_round_trips_and_reports_a_missing_id() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        store.insert(&task(1, "one")).unwrap();
        store.insert(&task(2, "two")).unwrap();
        store.set_ended(&tid(2), Lifecycle::Done, Runtime::None, Turn::Waiting, "2031-01-01T00:00:00Z").unwrap();
        let got = store.list().unwrap();
        assert_eq!((got[0].lifecycle, got[0].runtime, got[0].turn), (Lifecycle::Open, Runtime::Starting, Turn::New));
        assert_eq!((got[1].lifecycle, got[1].runtime, got[1].turn), (Lifecycle::Done, Runtime::None, Turn::Waiting));
        assert_eq!(got[1].updated_at, "2031-01-01T00:00:00Z");
        assert_eq!(store.set_ended(&tid(9), Lifecycle::Done, Runtime::None, Turn::New, "t"), Err(AppError::NotFound));
    }

    #[test]
    fn migration_two_adds_the_runtime_id_and_renames_the_old_turn() {
        let dir = scratch();
        let path = dir.db();
        let conn = Connection::open(&path).unwrap();
        let first = format!("{}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 1;", MIGRATIONS[0]);
        conn.execute_batch(&first).unwrap();
        conn.execute_batch(
            "INSERT INTO tasks VALUES ('00000000-0000-4000-8000-000000000001','000000','t','sl','o','/w','OPEN','STARTING','NONE',\
             '00000000-0000-4000-8000-000000000002','lb-x','a','a')",
        )
        .unwrap();
        drop(conn);
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
        let got = &store.list().unwrap()[0];
        assert_eq!((got.turn, got.runtime_id.as_ref()), (Turn::New, None));
    }

    #[test]
    fn set_runtime_round_trips_and_reports_a_missing_id() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        store.insert(&task(1, "one")).unwrap();
        let info = RuntimeInfo {
            runtime_id: Some(RuntimeId::from_bytes([9; 16])),
            runtime: Runtime::Paused,
            recovery: Recovery::Resumable,
            claude_started: true,
        };
        store.set_runtime(&tid(1), &info, "2031-01-01T00:00:00Z").unwrap();
        let got = &store.list().unwrap()[0];
        assert_eq!((got.runtime, got.recovery, got.claude_started), (Runtime::Paused, Recovery::Resumable, true));
        assert_eq!(got.runtime_id, info.runtime_id);
        assert_eq!(store.set_runtime(&tid(9), &info, "t"), Err(AppError::NotFound));
    }

    #[test]
    fn migration_four_marks_live_or_past_new_rows_as_started() {
        let dir = scratch();
        let path = dir.db();
        let conn = Connection::open(&path).unwrap();
        let old = MIGRATIONS[..3].join("\n");
        conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 3;"))
            .unwrap();
        conn.execute_batch(
            "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id, \
             tmux_session, created_at, updated_at) VALUES ('00000000-0000-4000-8000-000000000001','000001','t','sl1','o','/w','OPEN','LIVE','NEW','00000000-0000-4000-8000-000000000011','lb-1','a','a'),('00000000-0000-4000-8000-000000000002','000002','t','sl2','o','/w','OPEN','NONE','WAITING','00000000-0000-4000-8000-000000000012','lb-2','a','a'),('00000000-0000-4000-8000-000000000003','000003','t','sl3','o','/w','OPEN','NONE','NEW','00000000-0000-4000-8000-000000000013','lb-3','a','a')",
        )
        .unwrap();
        drop(conn);
        let got = SqliteStore::open(&path).unwrap().list().unwrap();
        assert_eq!((got[0].recovery, got[0].claude_started), (Recovery::None, true));
        assert!(got[1].claude_started, "a turn past NEW proves Claude ran");
        assert!(!got[2].claude_started, "a NEW turn with no live runtime proves nothing");
    }

    #[test]
    fn a_duplicate_id_is_a_storage_error() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        store.insert(&task(1, "one")).unwrap();
        assert_eq!(store.insert(&task(1, "again")), Err(AppError::Storage));
    }

    #[test]
    fn a_duplicate_tmux_session_is_a_storage_error() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        store.insert(&task(1, "one")).unwrap();
        let same_session = TaskRecord { tmux_session: task(1, "").tmux_session, ..task(2, "two") };
        assert_eq!(store.insert(&same_session), Err(AppError::Storage));
    }

    #[test]
    fn the_database_and_its_wal_files_are_owner_only() {
        let dir = scratch();
        let store = SqliteStore::open(&dir.db()).unwrap();
        store.insert(&task(1, "one")).unwrap();
        for suffix in ["", "-wal", "-shm"] {
            let file = dir.0.join(format!("state.db{suffix}"));
            let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", file.display());
        }
    }
}
