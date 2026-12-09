//! The `channel_surfaces` and `channel_outbox` tables (TELEGRAM_PLAN slice T3). The outbox holds redacted text only:
//! every write takes an [`Outgoing`]. Times are Unix milliseconds. Both tables cascade with the task.

use super::SqliteStore;
use super::refs::{self, Ref};
use lobstah_core::telegram::Outgoing;
use lobstah_tasks::AppError;
use rusqlite::{OptionalExtension, params};

/// The most queued messages one task keeps (SPEC 81.4 rule 4). A message is one group of chunk rows.
/// A full queue drops its oldest whole message of plain text. A topic-state row is never dropped for the cap.
pub const OUTBOX_CAP_PER_TASK: usize = 200;
/// The most sent rows kept, for the event key check.
const SENT_KEPT: i64 = 100;

/// One queued row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    pub id: i64,
    /// Empty for a farewell row: it has no task.
    pub task_id: String,
    /// The chat and thread of a farewell row. Zero for the others.
    pub chat_id: i64,
    pub thread_id: i64,
    /// The calls of a farewell row that are done.
    pub step: u32,
    pub group_id: i64,
    pub kind: String,
    pub text: String,
    pub alert: bool,
    pub attempts: u32,
    pub created_at: i64,
}

/// What an enqueue did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Enqueued {
    /// Ids of the new rows. Empty when the event key was already used.
    pub ids: Vec<i64>,
    /// Ids of the rows of the oldest messages dropped to keep the cap.
    pub dropped: Vec<i64>,
}

/// The topic row of a task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicRow {
    pub chat_id: i64,
    pub thread_id: i64,
    pub title: String,
    pub closed: bool,
    /// Unix ms when the topic was created.
    pub created_at: i64,
    /// The earliest Unix ms a gone topic may be replaced. Negative: not until a send or edit is confirmed.
    pub recreate_ok_at: i64,
}

fn storage<T>(r: rusqlite::Result<T>) -> Result<T, AppError> {
    r.map_err(|_| AppError::Storage)
}

const ROW: &str = "SELECT id, task_id, group_id, kind, text, alert, attempts, created_at, area_ref, thread_ref, step
                   FROM channel_outbox";

/// One head per task, and every farewell row is its own head.
const HEAD_KEY: &str = "coalesce(task_id, 'f' || id)";

/// Drops the oldest whole messages of plain text over the cap. Returns the ids of the rows removed.
fn drop_over_cap(tx: &rusqlite::Transaction<'_>, task_id: &str) -> Result<Vec<i64>, AppError> {
    let cap = i64::try_from(OUTBOX_CAP_PER_TASK).unwrap_or(i64::MAX);
    let sql = "SELECT group_id FROM channel_outbox WHERE task_id = ?1 AND state = 'queued' AND kind = 'message'
               GROUP BY group_id ORDER BY group_id DESC LIMIT -1 OFFSET ?2";
    // no-mut: query_map needs &mut
    let mut stmt = storage(tx.prepare(sql))?;
    let groups: Vec<i64> = storage(storage(stmt.query_map(params![task_id, cap], |r| r.get(0)))?.collect())?;
    drop(stmt);
    let mut gone = Vec::new(); // no-mut: filled per group
    for g in groups {
        // no-mut: query_map needs &mut
        let mut ids = storage(tx.prepare(
            "SELECT id FROM channel_outbox WHERE task_id = ?1 AND group_id = ?2 AND kind = 'message' AND state = 'queued'",
        ))?;
        let found: Vec<i64> = storage(storage(ids.query_map(params![task_id, g], |r| r.get(0)))?.collect())?;
        drop(ids);
        storage(tx.execute(
            "DELETE FROM channel_outbox WHERE task_id = ?1 AND group_id = ?2 AND kind = 'message' AND state = 'queued'",
            params![task_id, g],
        ))?;
        gone.extend(found);
    }
    Ok(gone)
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<OutboxRow> {
    Ok(OutboxRow {
        id: r.get(0)?,
        task_id: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
        chat_id: refs::col(r, 8)?,
        thread_id: refs::col(r, 9)?,
        step: u32::try_from(r.get::<_, i64>(10)?).unwrap_or(0),
        group_id: r.get(2)?,
        kind: r.get(3)?,
        text: r.get(4)?,
        alert: r.get::<_, i64>(5)? != 0,
        attempts: u32::try_from(r.get::<_, i64>(6)?).unwrap_or(u32::MAX),
        created_at: r.get(7)?,
    })
}

impl SqliteStore {
    /// Queues one row per chunk, in order, under one transaction. The chunks share a `group_id`.
    /// `key` is an event key: a second enqueue with the same key queues nothing. Over the cap the oldest rows go.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    pub fn telegram_enqueue(
        &self,
        task_id: &str,
        kind: &str,
        chunks: &[Outgoing],
        key: Option<&str>,
        alert: bool,
        now_ms: i64,
    ) -> Result<Enqueued, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = super::write_tx::write_tx(&conn)?;
        if let Some(k) = key {
            let used: Option<i64> = storage(
                tx.query_row("SELECT id FROM channel_outbox WHERE event_key = ?1", [k], |r| r.get(0)).optional(),
            )?;
            if used.is_some() {
                return Ok(Enqueued::default());
            }
        }
        let mut out = Enqueued::default(); // no-mut: filled row by row
        for (i, chunk) in chunks.iter().enumerate() {
            let key = if i == 0 { key } else { None };
            let sql = "INSERT INTO channel_outbox (task_id, kind, text, event_key, alert, created_at)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
            storage(tx.execute(sql, params![task_id, kind, chunk.as_str(), key, i64::from(alert), now_ms]))?;
            let id = tx.last_insert_rowid();
            let group = out.ids.first().copied().unwrap_or(id);
            storage(tx.execute("UPDATE channel_outbox SET group_id = ?1 WHERE id = ?2", [group, id]))?;
            out.ids.push(id);
        }
        out.dropped = drop_over_cap(&tx, task_id)?;
        storage(tx.commit())?;
        Ok(out)
    }

    /// Queues the farewell of a deleted task: one row that holds the chat and thread of the task's topic.
    /// It has no task, so the delete does not remove it. A task with no topic queues nothing. A topic gets one farewell:
    /// the event key holds its chat and thread, so a retried delete queues no second row. Returns whether a row was queued.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_queue_farewell(&self, task_id: &str, title: &Outgoing, now_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql =
            "INSERT OR IGNORE INTO channel_outbox (task_id, kind, text, event_key, area_ref, thread_ref, created_at)
                   SELECT NULL, 'farewell', ?2, 'farewell:' || area_ref || ':' || thread_ref, area_ref, thread_ref, ?3
                   FROM channel_surfaces WHERE task_id = ?1";
        let n = storage(conn.execute(sql, params![task_id, title.as_str(), now_ms]))?;
        Ok(n > 0)
    }

    /// Records the calls of a farewell row that are done.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_set_step(&self, id: i64, step: u32) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        storage(conn.execute("UPDATE channel_outbox SET step = ?1 WHERE id = ?2", params![i64::from(step), id]))
            .map(|_| ())
    }

    /// The oldest queued row of each task whose next try is due, in id order. A task waits for its oldest row.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_heads_due(&self, now_ms: i64) -> Result<Vec<OutboxRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "{ROW} WHERE state = 'queued' AND next_try_at <= ?1 AND id IN
             (SELECT min(id) FROM channel_outbox WHERE state = 'queued' GROUP BY {HEAD_KEY}) ORDER BY id"
        );
        // no-mut: query_map needs &mut
        let mut stmt = storage(conn.prepare(&sql))?;
        storage(storage(stmt.query_map([now_ms], row))?.collect())
    }

    /// The earliest next try among the oldest queued rows, or `None` when nothing is queued.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_next_due(&self) -> Result<Option<i64>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT min(next_try_at) FROM channel_outbox WHERE state = 'queued' AND id IN
                   (SELECT min(id) FROM channel_outbox WHERE state = 'queued' GROUP BY coalesce(task_id, 'f' || id))";
        storage(conn.query_row(sql, [], |r| r.get::<_, Option<i64>>(0)))
    }

    /// Marks a row sent. The newest rows stay for the event key check.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_mark_sent(&self, id: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        storage(conn.execute("UPDATE channel_outbox SET state = 'sent' WHERE id = ?1", [id]))?;
        let prune = "DELETE FROM channel_outbox WHERE state = 'sent' AND id <=
                     (SELECT max(id) FROM channel_outbox WHERE state = 'sent') - ?1";
        storage(conn.execute(prune, [SENT_KEPT])).map(|_| ())
    }

    /// Records a failed attempt and the next try time.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_retry(&self, id: i64, attempts: u32, next_try_ms: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_outbox SET attempts = ?1, next_try_at = ?2 WHERE id = ?3";
        storage(conn.execute(sql, params![i64::from(attempts), next_try_ms, id])).map(|_| ())
    }

    /// Drops one queued row.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_drop(&self, id: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        storage(conn.execute("DELETE FROM channel_outbox WHERE id = ?1 AND state = 'queued'", [id])).map(|_| ())
    }

    /// Drops the queued rows of one message: the rows of the task with that group id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_drop_group(&self, task_id: &str, group_id: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "DELETE FROM channel_outbox WHERE task_id = ?1 AND group_id = ?2 AND state = 'queued'";
        storage(conn.execute(sql, params![task_id, group_id]))
    }

    /// The number of queued rows of a task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_queued(&self, task_id: &str) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let n: i64 = storage(conn.query_row(
            "SELECT count(*) FROM channel_outbox WHERE task_id = ?1 AND state = 'queued'",
            [task_id],
            |r| r.get(0),
        ))?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    /// The topic row of a task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_topic(&self, task_id: &str) -> Result<Option<TopicRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT area_ref, thread_ref, current_title, closed, created_at, recreate_ok_at
                   FROM channel_surfaces WHERE task_id = ?1";
        let found = conn.query_row(sql, [task_id], |r| {
            Ok(TopicRow {
                chat_id: refs::col(r, 0)?,
                thread_id: refs::col(r, 1)?,
                title: r.get(2)?,
                closed: r.get::<_, i64>(3)? != 0,
                created_at: r.get(4)?,
                recreate_ok_at: r.get(5)?,
            })
        });
        storage(found.optional())
    }

    /// Writes the topic row of a task, replacing an older one.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_save_topic(&self, task_id: &str, t: &TopicRow, now_ms: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_surfaces
                   (task_id, area_ref, thread_ref, current_title, closed, recreate_ok_at, created_at, updated_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                   ON CONFLICT(task_id, channel) DO UPDATE SET area_ref = excluded.area_ref, thread_ref = excluded.thread_ref,
                   current_title = excluded.current_title, closed = excluded.closed,
                   recreate_ok_at = excluded.recreate_ok_at, created_at = excluded.created_at,
                   updated_at = excluded.updated_at, icon = 0";
        let args = params![
            task_id,
            Ref(t.chat_id),
            Ref(t.thread_id),
            t.title,
            i64::from(t.closed),
            t.recreate_ok_at,
            t.created_at,
            now_ms
        ];
        storage(conn.execute(sql, args)).map(|_| ())
    }

    /// Binds a task to an existing thread with an empty title, so the next title sync renames it. A thread that
    /// already has a task, or a task that already has a topic, gets no row. Returns whether a row was written.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_adopt_topic(
        &self,
        task_id: &str,
        chat_id: i64,
        thread_id: i64,
        now_ms: i64,
    ) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_surfaces
                   (task_id, area_ref, thread_ref, current_title, closed, recreate_ok_at, created_at, updated_at)
                   SELECT ?1, ?2, ?3, '', 0, 0, ?4, ?4
                   WHERE NOT EXISTS (SELECT 1 FROM channel_surfaces WHERE area_ref = ?2 AND thread_ref = ?3)
                   ON CONFLICT(task_id, channel) DO NOTHING";
        let n = storage(conn.execute(sql, params![task_id, Ref(chat_id), Ref(thread_id), now_ms]))?;
        Ok(n > 0)
    }

    /// Removes the topic row of a task. It does not touch Telegram.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_forget_topic(&self, task_id: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        storage(conn.execute("DELETE FROM channel_surfaces WHERE task_id = ?1", [task_id])).map(|_| ())
    }

    /// Stores the title Telegram confirmed.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_set_title(&self, task_id: &str, title: &str, now_ms: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_surfaces SET current_title = ?1, updated_at = ?2 WHERE task_id = ?3";
        storage(conn.execute(sql, params![title, now_ms, task_id])).map(|_| ())
    }

    /// Stores the closed flag Telegram confirmed.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_set_closed(&self, task_id: &str, closed: bool, now_ms: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_surfaces SET closed = ?1, updated_at = ?2 WHERE task_id = ?3";
        storage(conn.execute(sql, params![i64::from(closed), now_ms, task_id])).map(|_| ())
    }

    /// Sets the earliest time a gone topic of the task may be replaced.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_set_recreate_ok_at(&self, task_id: &str, at_ms: i64, now_ms: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_surfaces SET recreate_ok_at = ?1, updated_at = ?2 WHERE task_id = ?3";
        storage(conn.execute(sql, params![at_ms, now_ms, task_id])).map(|_| ())
    }

    /// The title and lifecycle name of a task, for a topic that has no row yet.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_task_title(&self, task_id: &str) -> Result<Option<(String, String)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let found = conn.query_row("SELECT title, lifecycle FROM tasks WHERE id = ?1", [task_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        });
        storage(found.optional())
    }
}
