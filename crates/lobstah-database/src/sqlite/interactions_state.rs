//! The state and message updates of `interactions`: expire, cancel, set the card message, read the queued card.

use super::SqliteStore;
use super::refs::Ref;
use lobstah_tasks::AppError;
use rusqlite::{OptionalExtension, params};

impl SqliteStore {
    /// Marks every pending interaction past its expiry `expired`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_expire_due(&self, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql =
            "UPDATE interactions SET state = 'expired', resolved_at = ?1 WHERE state = 'pending' AND expires_at <= ?1";
        conn.execute(sql, [now_ms]).map_err(|_| AppError::Storage)
    }

    /// Marks the pending interactions of one task `cancelled` and returns how many.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_cancel_task(&self, task_id: &str, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql =
            "UPDATE interactions SET state = 'cancelled', resolved_at = ?2 WHERE task_id = ?1 AND state = 'pending'";
        conn.execute(sql, params![task_id, now_ms]).map_err(|_| AppError::Storage)
    }

    /// Marks every pending interaction `cancelled`. The daemon calls it at start: a waiting hook died or lost its daemon.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_cancel_all(&self, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql =
            "UPDATE interactions SET state = 'cancelled', resolved_at = ?1, message_ref = NULL WHERE state = 'pending'";
        conn.execute(sql, [now_ms]).map_err(|_| AppError::Storage)
    }

    /// Stores the id of the message that shows the card.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_set_message(&self, id: i64, message_id: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("UPDATE interactions SET message_ref = ?2 WHERE id = ?1", params![id, Ref(message_id)])
            .map(|_| ())
            .map_err(|_| AppError::Storage)
    }

    /// The keyboard of the queued row of an interaction, when it has one.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_row_card(&self, row_id: i64) -> Result<Option<(i64, String)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT interaction_id, keyboard FROM channel_outbox
                   WHERE id = ?1 AND interaction_id IS NOT NULL AND keyboard IS NOT NULL";
        conn.query_row(sql, [row_id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(|_| AppError::Storage)
    }
}
