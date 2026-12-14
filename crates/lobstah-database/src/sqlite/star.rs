//! The star a person pinned on a task: `tasks.starred_at`, RFC 3339 text, NULL when not starred.

use lobstah_core::ids::TaskId;
use lobstah_tasks::AppError;
use rusqlite::{Connection, params};

/// Sets or clears the star. It leaves `updated_at` alone: a star is not activity.
pub(super) fn set(conn: &Connection, id: &TaskId, at: Option<&str>) -> Result<(), AppError> {
    match conn.execute("UPDATE tasks SET starred_at = ?1 WHERE id = ?2", params![at, id.as_str()]) {
        Ok(0) => Err(AppError::NotFound),
        Ok(_) => Ok(()),
        Err(_) => Err(AppError::Storage),
    }
}

pub(super) fn get(conn: &Connection, id: &TaskId) -> Result<Option<String>, AppError> {
    let found = conn.query_row("SELECT starred_at FROM tasks WHERE id = ?1", params![id.as_str()], |r| r.get(0));
    match found {
        Ok(at) => Ok(at),
        Err(rusqlite::Error::QueryReturnedNoRows) => Err(AppError::NotFound),
        Err(_) => Err(AppError::Storage),
    }
}

/// Writes `starred_at` alone, for the import, which keeps the imported `updated_at`.
pub(super) fn set_raw(conn: &Connection, id: &TaskId, at: &str) -> Result<(), AppError> {
    match conn.execute("UPDATE tasks SET starred_at = ?1 WHERE id = ?2", params![at, id.as_str()]) {
        Ok(0) => Err(AppError::NotFound),
        Ok(_) => Ok(()),
        Err(_) => Err(AppError::Storage),
    }
}
