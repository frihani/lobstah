//! The SQLite task store. One connection behind a mutex. The daemon is the only writer.

use std::fmt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use lobstah_core::ids::{RuntimeId, TaskId};
use lobstah_core::state::{Runtime, Turn};
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, RuntimeInfo, TaskRecord, TaskStore, TurnRow};
use rusqlite::{Connection, params};

/// The ownership mark in `PRAGMA application_id`: the ASCII bytes of `LBSR`.
const APPLICATION_ID: i64 = 0x4C42_5352;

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

fn version(conn: &Connection) -> Result<usize, StoreError> {
    let v: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok(usize::try_from(v).unwrap_or(usize::MAX))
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

impl TaskStore for SqliteStore {
    fn insert(&self, t: &TaskRecord) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        insert_row(&conn, t, false).map(|_| ()).map_err(|_| AppError::Storage)
    }

    fn insert_provisional(&self, t: &TaskRecord) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        insert_row(&conn, t, true).map(|_| ()).map_err(|_| AppError::Storage)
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
                "UPDATE tasks SET title = ?1, updated_at = ?2, provisional = 0 WHERE id = ?3",
                params![title, updated_at, id.as_str()],
            )
            .map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    fn mark_provisional(&self, id: &TaskId) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute("UPDATE tasks SET provisional = 1 WHERE id = ?1", params![id.as_str()])
            .map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    fn promote(&self, id: &TaskId, title: &str, slug: &str, updated_at: &str) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute(
                "UPDATE tasks SET title = ?1, slug = ?2, updated_at = ?3, provisional = 0 \
                 WHERE id = ?4 AND provisional = 1",
                params![title, slug, updated_at, id.as_str()],
            )
            .map_err(|_| AppError::Storage)?;
        Ok(changed > 0)
    }

    fn set_task_path(&self, id: &TaskId, path: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute("UPDATE tasks SET task_path = ?1 WHERE id = ?2", params![path, id.as_str()])
            .map_err(|_| AppError::Storage)?;
        if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
    }

    fn task_paths(&self) -> Result<Vec<(TaskId, String)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let rows = conn
            .prepare("SELECT id, task_path FROM tasks WHERE task_path <> '' ORDER BY created_at, rowid")
            // no-mut: query_map needs &mut Statement
            .and_then(|mut stmt| {
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(|_| AppError::Storage)?;
        rows.into_iter()
            .map(|(id, path)| TaskId::parse(&id).map(|id| (id, path)).map_err(|_| AppError::Storage))
            .collect()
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

    fn add_reply(&self, id: &TaskId, body: &str, created_at: &str, keep: usize) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = write_tx::write_tx(&conn)?;
        let keep = i64::try_from(keep).unwrap_or(i64::MAX);
        tx.execute(
            "INSERT INTO task_replies (task_id, created_at, body) VALUES (?1, ?2, ?3)",
            params![id.as_str(), created_at, body],
        )
        .map_err(|_| AppError::Storage)?;
        tx.execute(
            "DELETE FROM task_replies WHERE task_id = ?1 AND seq NOT IN \
             (SELECT seq FROM task_replies WHERE task_id = ?1 ORDER BY seq DESC LIMIT ?2)",
            params![id.as_str(), keep],
        )
        .map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)
    }

    fn replies(&self, id: &TaskId) -> Result<Vec<String>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let rows = conn
            .prepare("SELECT body FROM task_replies WHERE task_id = ?1 ORDER BY seq DESC")
            // no-mut: query_map needs &mut Statement
            .and_then(|mut stmt| stmt.query_map(params![id.as_str()], |r| r.get::<_, String>(0))?.collect());
        rows.map_err(|_| AppError::Storage)
    }

    fn delete_replies(&self, id: &TaskId) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("DELETE FROM task_replies WHERE task_id = ?1", params![id.as_str()])
            .map(|_| ())
            .map_err(|_| AppError::Storage)
    }

    fn set_first_prompt(&self, id: &TaskId, prompt: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE tasks SET first_prompt = ?1 WHERE id = ?2 AND first_prompt = ''";
        conn.execute(sql, params![prompt, id.as_str()]).map(|_| ()).map_err(|_| AppError::Storage)
    }

    fn first_prompt(&self, id: &TaskId) -> Result<String, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let found = conn.query_row("SELECT first_prompt FROM tasks WHERE id = ?1", params![id.as_str()], |r| r.get(0));
        match found {
            Ok(text) => Ok(text),
            Err(rusqlite::Error::QueryReturnedNoRows) => Err(AppError::NotFound),
            Err(_) => Err(AppError::Storage),
        }
    }

    fn set_pending_title(&self, id: &TaskId, title: &str) -> Result<(), AppError> {
        pending_title::set(&*self.conn.lock().map_err(|_| AppError::Storage)?, id, title)
    }

    fn pending_title(&self, id: &TaskId) -> Result<Option<String>, AppError> {
        pending_title::get(&*self.conn.lock().map_err(|_| AppError::Storage)?, id)
    }

    fn set_starred(&self, id: &TaskId, starred_at: Option<&str>, updated_at: &str) -> Result<(), AppError> {
        star::set(&*self.conn.lock().map_err(|_| AppError::Storage)?, id, starred_at, updated_at)
    }

    fn starred_at(&self, id: &TaskId) -> Result<Option<String>, AppError> {
        star::get(&*self.conn.lock().map_err(|_| AppError::Storage)?, id)
    }

    fn adopt_candidates(&self) -> Result<Vec<(TaskId, String)>, AppError> {
        adopt::candidates(&*self.conn.lock().map_err(|_| AppError::Storage)?)
    }

    fn adopt_path(&self, id: &TaskId, path: &str) -> Result<(), AppError> {
        adopt::adopt(&*self.conn.lock().map_err(|_| AppError::Storage)?, id, path)
    }

    fn is_adopted(&self, id: &TaskId) -> Result<bool, AppError> {
        adopt::is_adopted(&*self.conn.lock().map_err(|_| AppError::Storage)?, id)
    }

    fn is_imported(&self, id: &TaskId) -> Result<bool, AppError> {
        adopt::is_imported(&*self.conn.lock().map_err(|_| AppError::Storage)?, id)
    }

    fn open_turn(&self, id: &TaskId, prompt: &str, now: &str) -> Result<(), AppError> {
        turns::open(&*self.conn.lock().map_err(|_| AppError::Storage)?, id.as_str(), prompt, now)
    }

    fn close_turn(&self, id: &TaskId, reply: Option<&str>, now: &str) -> Result<bool, AppError> {
        turns::close(&*self.conn.lock().map_err(|_| AppError::Storage)?, id.as_str(), reply, now)
    }

    fn count_finished_turns(&self, id: &TaskId) -> Result<usize, AppError> {
        turns::count_finished(&*self.conn.lock().map_err(|_| AppError::Storage)?, id.as_str())
    }

    fn turns(&self, id: &TaskId) -> Result<Vec<TurnRow>, AppError> {
        turns::list(&*self.conn.lock().map_err(|_| AppError::Storage)?, id.as_str())
    }

    fn delete(&self, id: &TaskId) -> Result<(), AppError> {
        remove::delete_task(&*self.conn.lock().map_err(|_| AppError::Storage)?, id.as_str())
    }
}

mod activity;
mod adopt;
mod bets;
mod channel_cards;
mod channel_cols;
mod channel_outbox;
mod channel_state;
mod channel_surfaces;
mod import;
mod inputs;
mod interactions;
mod interactions_end;
mod migration25;
mod migration27;
mod migrations;
mod owner;
mod pending_title;
mod star;
mod reminders;
mod remove;
mod rows;
mod search;
mod search_db;
mod turns;
mod write_tx;
pub use channel_outbox::OUTBOX_CAP_PER_TASK;
pub use import::{BetImport, ChatImport, HISTORY_TABLES, HistoryTable, ImportSurface, Imported};
use migrations::MIGRATIONS;
use owner::{check_owner, check_owner_open, create_private};
use rows::{COLUMNS, insert_row, row_to_task};
pub use search_db::SearchDb;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_channel;
#[cfg(test)]
mod tests_channel24;
#[cfg(test)]
mod tests_channel25;
#[cfg(test)]
mod tests_channel_port;
#[cfg(test)]
mod tests_icons;
#[cfg(test)]
mod tests_inputs;
#[cfg(test)]
mod tests_interactions;
#[cfg(test)]
mod tests_outbox;
#[cfg(test)]
mod tests_reminders;
#[cfg(test)]
mod tests_search;
#[cfg(test)]
mod tests_telegram;
#[cfg(test)]
mod tests_turns;
