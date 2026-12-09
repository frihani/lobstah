//! The `reminders` table (SPEC 68.2). Part 1 inserts, lists, finds and cancels. Nothing fires a row.

use super::SqliteStore;
use lobstah_core::ids::TaskId;
use lobstah_tasks::{AppError, ReminderRow, ReminderStore};
use rusqlite::{Connection, Row, params};

const COLUMNS: &str = "id, task_id, prompt, created_at, due_at, fired_at, fired_via, cancelled_at, recur, keep_open, \
     stuck_notified_at";

fn read(r: &Row<'_>) -> rusqlite::Result<ReminderRow> {
    let task: String = r.get(1)?;
    Ok(ReminderRow {
        id: r.get(0)?,
        task_id: TaskId::parse(&task).map_err(|_| rusqlite::Error::InvalidQuery)?,
        prompt: r.get(2)?,
        created_at: r.get(3)?,
        due_at: r.get(4)?,
        fired_at: r.get(5)?,
        fired_via: r.get(6)?,
        cancelled_at: r.get(7)?,
        recur: r.get(8)?,
        keep_open: r.get::<_, i64>(9)? != 0,
        stuck_notified_at: r.get(10)?,
    })
}

fn query(conn: &Connection, sql: &str, args: &[&str]) -> Result<Vec<ReminderRow>, AppError> {
    conn.prepare(sql)
        // no-mut: query_map needs &mut Statement
        .and_then(|mut stmt| stmt.query_map(rusqlite::params_from_iter(args), read)?.collect::<Result<Vec<_>, _>>())
        .map_err(|_| AppError::Storage)
}

impl ReminderStore for SqliteStore {
    fn insert_reminder(&self, row: &ReminderRow) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute(
            &format!("INSERT INTO reminders ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"),
            params![
                row.id,
                row.task_id.as_str(),
                row.prompt,
                row.created_at,
                row.due_at,
                row.fired_at,
                row.fired_via,
                row.cancelled_at,
                row.recur,
                i64::from(row.keep_open),
                row.stuck_notified_at
            ],
        )
        .map(|_| ())
        .map_err(|_| AppError::Storage)
    }

    fn list_reminders(&self, all: bool) -> Result<Vec<ReminderRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let keep = if all { "" } else { " AND fired_at = ''" };
        let sql = format!(
            "SELECT {COLUMNS} FROM reminders WHERE cancelled_at = ''{keep} ORDER BY (fired_at <> ''), due_at, created_at, id"
        );
        query(&conn, &sql, &[])
    }

    fn find_reminders(&self, id: &str) -> Result<Vec<ReminderRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "SELECT {COLUMNS} FROM reminders WHERE id = ?1 OR substr(replace(id, '-', ''), 1, 6) = ?1 ORDER BY id"
        );
        query(&conn, &sql, &[id])
    }

    fn cancel_reminder(&self, id: &str, now: &str) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute(
                "UPDATE reminders SET cancelled_at = ?2 WHERE id = ?1 AND fired_at = '' AND cancelled_at = ''",
                params![id, now],
            )
            .map_err(|_| AppError::Storage)?;
        Ok(changed > 0)
    }

    fn due_reminders(&self, now: &str, limit: usize) -> Result<Vec<ReminderRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "SELECT {COLUMNS} FROM reminders WHERE fired_at = '' AND cancelled_at = '' AND due_at <= ?1 \
             ORDER BY due_at, created_at, id LIMIT {limit}"
        );
        query(&conn, &sql, &[now])
    }

    fn mark_fired(&self, id: &str, via: &str, now: &str) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let changed = conn
            .execute(
                "UPDATE reminders SET fired_at = ?2, fired_via = ?3 WHERE id = ?1 AND fired_at = '' AND cancelled_at = ''",
                params![id, now, via],
            )
            .map_err(|_| AppError::Storage)?;
        Ok(changed > 0)
    }

    fn set_stop_when_idle(&self, task: &TaskId, on: bool) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("UPDATE tasks SET stop_when_idle = ?2 WHERE id = ?1", params![task.as_str(), i64::from(on)])
            .map(|_| ())
            .map_err(|_| AppError::Storage)
    }

    fn stop_when_idle(&self, task: &TaskId) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        match conn
            .query_row("SELECT stop_when_idle FROM tasks WHERE id = ?1", params![task.as_str()], |r| r.get::<_, i64>(0))
        {
            Ok(v) => Ok(v != 0),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(_) => Err(AppError::Storage),
        }
    }
}

/// A DONE or ARCHIVED task whose topic is not flagged closed. `finished_at` is `completed_at`, else `updated_at`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishedTopic {
    pub task_id: String,
    pub title: String,
    pub lifecycle: String,
    pub finished_at: String,
}

impl SqliteStore {
    /// Sets `stuck_notified_at` of a reminder that has none. True when the row changed.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn reminder_mark_stuck(&self, id: &str, now: &str) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE reminders SET stuck_notified_at = ?2 WHERE id = ?1 AND stuck_notified_at = ''";
        conn.execute(sql, params![id, now]).map(|n| n > 0).map_err(|_| AppError::Storage)
    }

    /// Finished tasks that have a topic row with `closed = 0` and no queued topic row, oldest first.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn finished_open_topics(&self) -> Result<Vec<FinishedTopic>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT t.id, t.title, t.lifecycle,
                   CASE WHEN t.completed_at <> '' THEN t.completed_at ELSE t.updated_at END
                   FROM tasks t JOIN channel_surfaces p ON p.task_id = t.id
                   WHERE p.closed = 0 AND t.lifecycle IN ('DONE', 'ARCHIVED')
                   AND NOT EXISTS (SELECT 1 FROM channel_outbox o
                                   WHERE o.task_id = t.id AND o.state = 'queued' AND o.kind LIKE 'topic%')
                   ORDER BY 4, t.id";
        let map = |r: &Row<'_>| {
            Ok(FinishedTopic { task_id: r.get(0)?, title: r.get(1)?, lifecycle: r.get(2)?, finished_at: r.get(3)? })
        };
        conn.prepare(sql)
            // no-mut: query_map needs &mut Statement
            .and_then(|mut stmt| stmt.query_map([], map)?.collect::<Result<Vec<_>, _>>())
            .map_err(|_| AppError::Storage)
    }
}
