//! The `telegram_state` table: the next update offset, one row. A write never lowers it.

use super::SqliteStore;
use lobstah_tasks::AppError;
use rusqlite::OptionalExtension;

impl SqliteStore {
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
