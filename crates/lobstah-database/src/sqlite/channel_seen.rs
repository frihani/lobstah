//! The `channel_seen` table: dedup of inbound channel events. Nothing calls it yet (CHANNEL_PLAN slice S2b).

use super::SqliteStore;
use lobstah_tasks::AppError;

impl SqliteStore {
    /// Records one inbound event key. Returns true when the key is new, false when it was seen before.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn channel_seen_insert(&self, channel: &str, key: &str, now_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT OR IGNORE INTO channel_seen (channel, key, seen_at) VALUES (?1, ?2, ?3)";
        conn.execute(sql, rusqlite::params![channel, key, now_ms]).map(|n| n > 0).map_err(|_| AppError::Storage)
    }

    /// Deletes the keys seen before `before_ms` and returns how many.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn channel_seen_prune(&self, before_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("DELETE FROM channel_seen WHERE seen_at < ?1", [before_ms]).map_err(|_| AppError::Storage)
    }
}
