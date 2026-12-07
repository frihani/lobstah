//! The `telegram_state` table: the next update offset, one row. A write never lowers it.

use super::SqliteStore;
use lobstah_tasks::AppError;
use rusqlite::OptionalExtension;

impl SqliteStore {
    /// Chat id and thread id of the open topics whose task shows the typing indicator, at most `limit`, by task id.
    /// The SQL repeats `lobstah_core::telegram::typing::shows_activity`. Test `the_sql_and_shows_activity_agree` keeps them equal.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_topics_working(&self, limit: usize) -> Result<Vec<(i64, i64)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT tt.chat_id, tt.thread_id FROM tasks t JOIN telegram_topics tt ON tt.task_id = t.id
                   WHERE t.lifecycle = 'OPEN' AND tt.closed = 0
                     AND (t.runtime = 'STARTING' OR (t.runtime = 'LIVE' AND t.turn = 'WORKING'))
                   ORDER BY t.id LIMIT ?1";
        let mut stmt = conn.prepare(sql).map_err(|_| AppError::Storage)?; // no-mut: query_map needs &mut
        let rows = stmt
            .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|_| AppError::Storage)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|_| AppError::Storage)
    }

    /// The stored next offset, or 0 when none is stored yet.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_offset(&self) -> Result<i64, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.query_row("SELECT next_offset FROM telegram_state WHERE id = 1", [], |r| r.get::<_, i64>(0))
            .optional()
            .map(|v| v.unwrap_or(0))
            .map_err(|_| AppError::Storage)
    }

    /// Stores `next` when it is higher than the stored value. A lower value changes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn set_telegram_offset(&self, next: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute(
            "INSERT INTO telegram_state (id, next_offset) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET next_offset = max(next_offset, excluded.next_offset)",
            [next],
        )
        .map(|_| ())
        .map_err(|_| AppError::Storage)
    }
}

use lobstah_core::telegram::Outgoing;
use rusqlite::params;

impl SqliteStore {
    /// The task whose topic has this chat and thread id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_task_of_thread(&self, chat_id: i64, thread_id: i64) -> Result<Option<String>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT task_id FROM telegram_topics WHERE chat_id = ?1 AND thread_id = ?2";
        conn.query_row(sql, params![chat_id, thread_id], |r| r.get(0)).optional().map_err(|_| AppError::Storage)
    }

    /// Queues one silent-by-default reply for a chat and thread. The row has no task, so a delete removes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_enqueue_direct(
        &self,
        chat_id: i64,
        thread_id: i64,
        text: &Outgoing,
        now_ms: i64,
    ) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO telegram_outbox (task_id, kind, text, chat_id, thread_id, created_at)
                   VALUES (NULL, 'message', ?1, ?2, ?3, ?4)";
        conn.execute(sql, params![text.as_str(), chat_id, thread_id, now_ms]).map(|_| ()).map_err(|_| AppError::Storage)
    }
}
