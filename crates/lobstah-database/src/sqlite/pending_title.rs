//! The session title kept until the task is done or archived.

use lobstah_core::ids::TaskId;
use lobstah_tasks::AppError;
use rusqlite::{Connection, params};

/// Stores the title. Empty text stores NULL, as the Go original does.
pub(super) fn set(conn: &Connection, id: &TaskId, title: &str) -> Result<(), AppError> {
    let value = (!title.is_empty()).then_some(title);
    let sql = "UPDATE tasks SET pending_title = ?1 WHERE id = ?2";
    match conn.execute(sql, params![value, id.as_str()]) {
        Ok(0) => Err(AppError::NotFound),
        Ok(_) => Ok(()),
        Err(_) => Err(AppError::Storage),
    }
}

pub(super) fn get(conn: &Connection, id: &TaskId) -> Result<Option<String>, AppError> {
    let found = conn.query_row("SELECT pending_title FROM tasks WHERE id = ?1", params![id.as_str()], |r| r.get(0));
    match found {
        Ok(title) => Ok(title),
        Err(rusqlite::Error::QueryReturnedNoRows) => Err(AppError::NotFound),
        Err(_) => Err(AppError::Storage),
    }
}
