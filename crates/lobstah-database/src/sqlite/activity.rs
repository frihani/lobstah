//! The `last_activity_at` column of `tasks` (entry 15). Empty text means no activity was recorded.

use super::SqliteStore;
use lobstah_core::ids::TaskId;
use lobstah_tasks::{ActivityStore, AppError};
use rusqlite::params;

impl ActivityStore for SqliteStore {
    fn touch_activity(&self, id: &TaskId, at: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("UPDATE tasks SET last_activity_at = ?2 WHERE id = ?1", params![id.as_str(), at])
            .map(|_| ())
            .map_err(|_| AppError::Storage)
    }

    fn last_activity(&self, id: &TaskId) -> Result<String, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        match conn.query_row("SELECT last_activity_at FROM tasks WHERE id = ?1", params![id.as_str()], |r| r.get(0)) {
            Ok(v) => Ok(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(String::new()),
            Err(_) => Err(AppError::Storage),
        }
    }
}
