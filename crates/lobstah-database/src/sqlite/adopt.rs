//! Adoption of the Go folder of an imported task: the queries only. The disk checks are in `lobstah-tasks`.

use lobstah_core::ids::TaskId;
use lobstah_tasks::AppError;
use rusqlite::{Connection, params};

fn storage<T>(r: rusqlite::Result<T>) -> Result<T, AppError> {
    r.map_err(|_| AppError::Storage)
}

/// Imported tasks with no planned path, and the path the Go original kept for each. Empty without the import tables.
pub(super) fn candidates(conn: &Connection) -> Result<Vec<(TaskId, String)>, AppError> {
    let has: i64 = storage(conn.query_row(
        "SELECT count(*) FROM pragma_table_info('import_go_tasks') WHERE name IN ('id', 'task_path')",
        [],
        |r| r.get(0),
    ))?;
    if has < 2 {
        return Ok(Vec::new());
    }
    let sql = "SELECT t.id, g.task_path FROM tasks t JOIN import_go_tasks g ON g.id = t.id \
               WHERE t.task_path = '' AND t.adopted = 0 AND typeof(g.task_path) = 'text' AND g.task_path <> '' \
               ORDER BY t.created_at, t.rowid";
    // no-mut: query_map needs &mut Statement
    let rows = storage(conn.prepare(sql).and_then(|mut stmt| {
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<Result<Vec<_>, _>>()
    }))?;
    rows.into_iter().map(|(id, p)| TaskId::parse(&id).map(|id| (id, p)).map_err(|_| AppError::Storage)).collect()
}

/// Stores the path and the adopted mark, only while the task has no path.
pub(super) fn adopt(conn: &Connection, id: &TaskId, path: &str) -> Result<(), AppError> {
    let sql = "UPDATE tasks SET task_path = ?1, adopted = 1 WHERE id = ?2 AND task_path = ''";
    let changed = storage(conn.execute(sql, params![path, id.as_str()]))?;
    if changed == 0 { Err(AppError::NotFound) } else { Ok(()) }
}

pub(super) fn is_adopted(conn: &Connection, id: &TaskId) -> Result<bool, AppError> {
    match conn.query_row("SELECT adopted FROM tasks WHERE id = ?1", params![id.as_str()], |r| r.get::<_, i64>(0)) {
        Ok(n) => Ok(n != 0),
        Err(rusqlite::Error::QueryReturnedNoRows) => Err(AppError::NotFound),
        Err(_) => Err(AppError::Storage),
    }
}

/// True when the import history holds a row for the task. False when the import table or its `id` column is absent.
pub(super) fn is_imported(conn: &Connection, id: &TaskId) -> Result<bool, AppError> {
    let has: i64 = storage(conn.query_row(
        "SELECT count(*) FROM pragma_table_info('import_go_tasks') WHERE name = 'id'",
        [],
        |r| r.get(0),
    ))?;
    if has == 0 {
        return Ok(false);
    }
    let found: i64 = storage(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM import_go_tasks WHERE lower(id) = lower(?1))",
        params![id.as_str()],
        |r| r.get(0),
    ))?;
    Ok(found != 0)
}
