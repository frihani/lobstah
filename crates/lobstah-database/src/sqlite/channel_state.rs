//! The `channel_state` cursor, one row per channel, and the `channel_seen` table: dedup of inbound events.

use super::SqliteStore;
use lobstah_core::channel::ids::ChannelName;
use lobstah_tasks::{AppError, ChannelState};
use rusqlite::{OptionalExtension, params};

impl ChannelState for SqliteStore {
    fn cursor(&self, channel: &ChannelName) -> Result<Option<String>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT cursor FROM channel_state WHERE channel = ?1";
        conn.query_row(sql, [channel.as_str()], |r| r.get(0)).optional().map_err(|_| AppError::Storage)
    }

    fn set_cursor(&self, channel: &ChannelName, next: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute(
            "INSERT INTO channel_state (channel, cursor) VALUES (?1, ?2)
             ON CONFLICT(channel) DO UPDATE SET cursor = CASE
               WHEN CAST(excluded.cursor AS INTEGER) > CAST(cursor AS INTEGER) THEN excluded.cursor ELSE cursor END",
            params![channel.as_str(), next],
        )
        .map(|_| ())
        .map_err(|_| AppError::Storage)
    }

    fn seen_insert(&self, channel: &ChannelName, key: &str, now_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT OR IGNORE INTO channel_seen (channel, key, seen_at) VALUES (?1, ?2, ?3)";
        conn.execute(sql, params![channel.as_str(), key, now_ms]).map(|n| n > 0).map_err(|_| AppError::Storage)
    }

    fn seen_prune(&self, before_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("DELETE FROM channel_seen WHERE seen_at < ?1", [before_ms]).map_err(|_| AppError::Storage)
    }
}
