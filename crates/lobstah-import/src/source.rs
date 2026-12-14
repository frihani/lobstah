//! Safe read of the Go file: plain file reads copy it, SQLite opens only the copy.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use lobstah_database::{BetImport, HISTORY_TABLES, HistoryTable};
use rusqlite::types::Value;
use rusqlite::{Connection, Row};

use crate::chat::{GoTopic, OFFSET_KEY};
use crate::error::{ImportError, SourceFault};
use crate::map::{GoRuntime, GoSession, GoTask};

/// The ownership mark of a database the rewrite made.
const RUST_APPLICATION_ID: i64 = 0x4C42_5352;
const MAGIC: &[u8; 16] = b"SQLite format 3\0";
const SIDE_FILES: [&str; 2] = ["-wal", "-shm"];

/// Everything read from the Go file.
#[derive(Debug, Default)]
pub struct Snapshot {
    pub tasks: Vec<GoTask>,
    pub sessions: BTreeMap<String, Vec<GoSession>>,
    pub runtimes: BTreeMap<String, Vec<GoRuntime>>,
    pub turn_tasks: BTreeSet<String>,
    pub topics: Vec<GoTopic>,
    /// The text of the Go `telegram_update_offset` row, when it exists.
    pub offset: Option<String>,
    pub history: Vec<HistoryTable>,
    /// Task id and the Go `pending_title`, for each task that has one. Empty when the source has no such column.
    pub pending_titles: Vec<(String, String)>,
    /// Task id and the Go `starred_at` text, for each starred task. Empty when the source has no such column.
    pub starred: Vec<(String, String)>,
    /// The Go predictions. Empty when the source has no `bets` table.
    pub bets: BetImport,
}

/// The scratch directory. Dropping it deletes it, on every path out of the read.
struct Scratch {
    dir: PathBuf,
    created_parent: Option<PathBuf>,
}

impl Scratch {
    fn create(state_dir: &Path) -> Result<Self, ImportError> {
        let created_parent = (!state_dir.exists()).then(|| state_dir.to_path_buf());
        let io = |e: std::io::Error| ImportError::Io(e.to_string());
        DirBuilder::new().recursive(true).mode(0o700).create(state_dir).map_err(io)?;
        let dir = state_dir.join(format!("{SCRATCH_PREFIX}{}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&dir).map_err(io)?;
        Ok(Self { dir, created_parent })
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
        if let Some(parent) = &self.created_parent {
            let _ = fs::remove_dir(parent);
        }
    }
}

const SCRATCH_PREFIX: &str = ".import-scratch-";

/// Removes every leftover scratch entry directly in `state_dir`. A symlink is removed, never followed.
///
/// # Errors
///
/// Fails with an error that names the path of an entry that cannot be removed.
pub fn clear_stale(state_dir: &Path) -> Result<(), ImportError> {
    let Ok(entries) = fs::read_dir(state_dir) else { return Ok(()) };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(SCRATCH_PREFIX) {
            continue;
        }
        let path = entry.path();
        let done = match entry.file_type() {
            Ok(t) if t.is_symlink() => fs::remove_file(&path),
            Ok(t) if t.is_dir() => fs::remove_dir_all(&path),
            _ => Ok(()),
        };
        done.map_err(|e| ImportError::Io(format!("cannot remove {}: {e}", path.display())))?;
    }
    Ok(())
}

fn side(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_owned(); // no-mut: push_str appends the suffix
    name.push(suffix);
    PathBuf::from(name)
}

/// The three source files as bytes. A side file that does not exist is `None`.
fn read_files(path: &Path) -> Result<[Option<Vec<u8>>; 3], std::io::Error> {
    let opt = |p: PathBuf| match fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    Ok([Some(fs::read(path)?), opt(side(path, SIDE_FILES[0]))?, opt(side(path, SIDE_FILES[1]))?])
}

fn fault(path: &Path, fault: SourceFault) -> ImportError {
    ImportError::Source { path: path.to_path_buf(), fault }
}

fn text(r: &Row<'_>, at: usize) -> rusqlite::Result<String> {
    Ok(r.get::<_, Option<String>>(at)?.unwrap_or_default())
}

fn valid_ident(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn copy_table(conn: &Connection, name: &str) -> rusqlite::Result<Option<HistoryTable>> {
    let mut info = conn.prepare("SELECT name, type FROM pragma_table_info(?1)")?; // no-mut: query_map needs &mut Statement
    let columns: Vec<(String, String)> =
        info.query_map([name], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    if columns.is_empty() || !columns.iter().all(|(c, _)| valid_ident(c)) {
        return Ok(None);
    }
    let list: Vec<String> = columns.iter().map(|(c, _)| format!("\"{c}\"")).collect();
    let mut stmt = conn.prepare(&format!("SELECT {} FROM {name}", list.join(", ")))?; // no-mut: query_map needs &mut Statement
    let width = columns.len();
    let rows = stmt
        .query_map([], |r| (0..width).map(|i| r.get::<_, Value>(i)).collect::<rusqlite::Result<Vec<_>>>())?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(HistoryTable { name: name.to_owned(), columns, rows }))
}

fn group<T>(rows: Vec<(String, T)>) -> BTreeMap<String, Vec<T>> {
    // no-mut: the fold accumulator
    rows.into_iter().fold(BTreeMap::new(), |mut acc, (k, v)| {
        acc.entry(k).or_default().push(v);
        acc
    })
}

/// The Go topic rows and the text of the offset row.
fn telegram(conn: &Connection) -> rusqlite::Result<(Vec<GoTopic>, Option<String>)> {
    // no-mut: query_map needs &mut Statement
    let mut stmt = conn.prepare(
        "SELECT task_id, chat_id, thread_id, current_title, created_at, updated_at, closed_at, topic_deleted_at \
         FROM telegram_topics ORDER BY created_at, task_id",
    )?;
    let topics = stmt
        .query_map([], |r| {
            Ok(GoTopic {
                task_id: text(r, 0)?,
                chat_id: r.get(1)?,
                thread_id: r.get(2)?,
                title: text(r, 3)?,
                created_at: text(r, 4)?,
                updated_at: text(r, 5)?,
                closed_at: r.get(6)?,
                topic_deleted_at: r.get(7)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut o = conn.prepare("SELECT value FROM daemon_state WHERE key = ?1")?; // no-mut: query_map needs &mut Statement
    let offset = o.query_map([OFFSET_KEY], |r| text(r, 0))?.next().transpose()?;
    Ok((topics, offset))
}

/// Reads the open copy. `None` when the file is not an original lobstah database.
fn query(conn: &Connection) -> rusqlite::Result<Option<Snapshot>> {
    let app: i64 = conn.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let mut names = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?; // no-mut: query_map needs &mut Statement
    let have: BTreeSet<String> = names.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    if app == RUST_APPLICATION_ID
        || !have.contains("schema_migrations")
        || !HISTORY_TABLES.iter().all(|t| have.contains(*t))
    {
        return Ok(None);
    }
    // no-mut: query_map needs &mut Statement
    let mut stmt = conn.prepare(
        "SELECT id, title, slug, origin, lifecycle_state, turn_state, runtime_state, recovery_state, root_cwd, \
         created_at, updated_at, completed_at, archived_at, launch_args_json FROM tasks ORDER BY created_at, id",
    )?; // no-mut: query_map needs &mut Statement
    let tasks = stmt
        .query_map([], |r| {
            Ok(GoTask {
                id: text(r, 0)?,
                title: text(r, 1)?,
                slug: text(r, 2)?,
                origin: text(r, 3)?,
                lifecycle: text(r, 4)?,
                turn: text(r, 5)?,
                runtime: text(r, 6)?,
                recovery: text(r, 7)?,
                root_cwd: text(r, 8)?,
                created_at: text(r, 9)?,
                updated_at: text(r, 10)?,
                completed_at: r.get(11)?,
                archived_at: r.get(12)?,
                launch_args_json: text(r, 13)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut s = conn.prepare("SELECT task_id, id, sequence, transcript_path, adopted, active FROM claude_sessions")?; // no-mut: query_map needs &mut Statement
    let sessions = s
        .query_map([], |r| {
            let session = GoSession {
                id: text(r, 1)?,
                sequence: r.get(2)?,
                transcript_path: r.get(3)?,
                adopted: r.get::<_, i64>(4)? != 0,
                active: r.get::<_, i64>(5)? != 0,
            };
            Ok((text(r, 0)?, session))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut rt = conn.prepare("SELECT task_id, id, tmux_session, state, started_at FROM runtimes")?; // no-mut: query_map needs &mut Statement
    let runtimes = rt
        .query_map([], |r| {
            let runtime =
                GoRuntime { id: text(r, 1)?, tmux_session: text(r, 2)?, state: text(r, 3)?, started_at: text(r, 4)? };
            Ok((text(r, 0)?, runtime))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut tt = conn.prepare("SELECT DISTINCT task_id FROM turns")?; // no-mut: query_map needs &mut Statement
    let turn_tasks = tt.query_map([], |r| text(r, 0))?.collect::<Result<BTreeSet<_>, _>>()?;
    let (topics, offset) = telegram(conn)?;
    let history = HISTORY_TABLES.iter().map(|t| copy_table(conn, t)).collect::<Result<Vec<_>, _>>()?;
    let Some(history) = history.into_iter().collect::<Option<Vec<_>>>() else { return Ok(None) };
    Ok(Some(Snapshot {
        tasks,
        sessions: group(sessions),
        runtimes: group(runtimes),
        turn_tasks,
        topics,
        offset,
        history,
        pending_titles: pending_titles(conn)?,
        starred: starred(conn)?,
        bets: crate::bets::read(conn)?,
    }))
}

fn has_column(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    let mut cols = conn.prepare("SELECT name FROM pragma_table_info('tasks')")?; // no-mut: query_map needs &mut Statement
    let names = cols.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(names.iter().any(|c| c == name))
}

fn starred(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    if !has_column(conn, "starred_at")? {
        return Ok(Vec::new());
    }
    let sql = "SELECT id, starred_at FROM tasks WHERE starred_at IS NOT NULL AND starred_at != '' ORDER BY id";
    let mut stmt = conn.prepare(sql)?; // no-mut: query_map needs &mut Statement
    stmt.query_map([], |r| Ok((text(r, 0)?, text(r, 1)?)))?.collect()
}

fn pending_titles(conn: &Connection) -> rusqlite::Result<Vec<(String, String)>> {
    let mut cols = conn.prepare("SELECT name FROM pragma_table_info('tasks')")?; // no-mut: query_map needs &mut Statement
    let names = cols.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    if !names.iter().any(|c| c == "pending_title") {
        return Ok(Vec::new());
    }
    let sql = "SELECT id, pending_title FROM tasks WHERE pending_title IS NOT NULL AND pending_title != '' ORDER BY id";
    let mut stmt = conn.prepare(sql)?; // no-mut: query_map needs &mut Statement
    stmt.query_map([], |r| Ok((text(r, 0)?, text(r, 1)?)))?.collect()
}

fn open_copy(scratch: &Scratch, files: &[Option<Vec<u8>>; 3]) -> Result<Connection, ImportError> {
    let io = |e: std::io::Error| ImportError::Io(e.to_string());
    let db = scratch.dir.join("source.db");
    for (suffix, bytes) in ["", SIDE_FILES[0], SIDE_FILES[1]].iter().zip(files) {
        if let Some(bytes) = bytes {
            fs::write(side(&db, suffix), bytes).map_err(io)?;
        }
    }
    Connection::open(&db).map_err(|e| ImportError::Io(e.to_string()))
}

/// Copies the source into a private directory inside `state_dir`, reads the copy, deletes it and checks the source did not change.
///
/// # Errors
///
/// Fails when the source is missing, is not SQLite, is not an original lobstah database, cannot be read or changed during the read.
pub fn read(from: &Path, state_dir: &Path) -> Result<Snapshot, ImportError> {
    let files = read_files(from).map_err(|e| {
        let kind =
            if e.kind() == ErrorKind::NotFound { SourceFault::Missing } else { SourceFault::Unreadable(e.to_string()) };
        fault(from, kind)
    })?;
    let header_ok = files[0].as_deref().is_some_and(|b| b.get(..MAGIC.len()) == Some(MAGIC.as_slice()));
    if !header_ok {
        return Err(fault(from, SourceFault::NotSqlite));
    }
    let scratch = Scratch::create(state_dir)?;
    let conn = open_copy(&scratch, &files)?;
    let snapshot = query(&conn).map_err(|e| fault(from, SourceFault::Unreadable(e.to_string())))?;
    drop(conn);
    let after = read_files(from).map_err(|e| fault(from, SourceFault::Unreadable(e.to_string())))?;
    if after != files {
        return Err(fault(from, SourceFault::Changed));
    }
    snapshot.ok_or_else(|| fault(from, SourceFault::NotOriginal))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{T1, TestDir, go_db};

    fn names(dir: &Path) -> Vec<String> {
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn reads_rows_and_leaves_source_and_state_dir_clean() {
        let t = TestDir::new();
        let src = t.join("go.db");
        go_db(&src, "");
        let before = fs::read(&src).unwrap();
        let snap = read(&src, &t.join("state")).unwrap();
        assert_eq!(snap.tasks.len(), 2);
        assert_eq!(snap.tasks[0].id, T1);
        assert_eq!(snap.sessions.len(), 2);
        assert_eq!(snap.runtimes[T1][0].tmux_session, "lb-0a1b2c-one");
        assert!(snap.turn_tasks.contains(T1));
        assert_eq!(snap.history.len(), 7);
        assert_eq!(fs::read(&src).unwrap(), before);
        assert!(!t.join("state").exists(), "the state directory this read made is removed");
        assert_eq!(names(&t.0).len(), 1);
    }

    #[test]
    fn the_scratch_copy_is_removed_when_the_read_fails() {
        let t = TestDir::new();
        let src = t.join("go.db");
        go_db(&src, "");
        fs::create_dir(t.join("state")).unwrap();
        let rust = t.join("rust.db");
        let conn = Connection::open(&rust).unwrap();
        conn.execute_batch(&format!("PRAGMA application_id = {RUST_APPLICATION_ID}; CREATE TABLE tasks (id TEXT);"))
            .unwrap();
        drop(conn);
        assert!(matches!(
            read(&rust, &t.join("state")),
            Err(ImportError::Source { fault: SourceFault::NotOriginal, .. })
        ));
        assert!(names(&t.join("state")).is_empty());
    }

    #[test]
    fn a_stale_scratch_entry_that_cannot_be_removed_is_an_error_naming_the_path() {
        use std::os::unix::fs::PermissionsExt;
        let t = TestDir::new();
        let stale = t.join("state").join(format!("{SCRATCH_PREFIX}1"));
        let locked = stale.join("sub");
        fs::create_dir_all(&locked).unwrap();
        fs::write(locked.join("f"), "x").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        let blocked = fs::write(locked.join("probe"), "x").is_err();
        let result = clear_stale(&t.join("state"));
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        if blocked {
            let msg = result.unwrap_err().to_string();
            assert!(msg.contains(&stale.display().to_string()), "{msg}");
        }
    }

    #[test]
    fn missing_and_foreign_files_are_named() {
        let t = TestDir::new();
        let state = t.join("state");
        assert!(matches!(
            read(&t.join("none.db"), &state),
            Err(ImportError::Source { fault: SourceFault::Missing, .. })
        ));
        fs::write(t.join("text.db"), "this is not a database\n").unwrap();
        assert!(matches!(
            read(&t.join("text.db"), &state),
            Err(ImportError::Source { fault: SourceFault::NotSqlite, .. })
        ));
        let plain = t.join("plain.db");
        Connection::open(&plain).unwrap().execute_batch("CREATE TABLE tasks (id TEXT);").unwrap();
        assert!(matches!(read(&plain, &state), Err(ImportError::Source { fault: SourceFault::NotOriginal, .. })));
        assert!(!state.exists());
    }

    #[test]
    fn rows_that_sit_in_the_wal_are_read() {
        let t = TestDir::new();
        let src = t.join("go.db");
        go_db(&src, "");
        let keep = Connection::open(&src).unwrap();
        keep.execute_batch("PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;").unwrap();
        keep.execute_batch("INSERT INTO daemon_state VALUES ('late', 'x', '2026-12-03T10:00:00Z');").unwrap();
        assert!(side(&src, "-wal").exists());
        let snap = read(&src, &t.join("state")).unwrap();
        let ds = snap.history.iter().find(|h| h.name == "daemon_state").unwrap();
        assert_eq!(ds.rows.len(), 2);
        drop(keep);
    }
}
