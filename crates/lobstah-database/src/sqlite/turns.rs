//! The `turns` table: one row per turn of a task.

use lobstah_tasks::{AppError, TurnRow, TurnState};
use rusqlite::{Connection, params};

/// Closes any turn still in progress as `INTERRUPTED`, then opens a new one. One transaction.
pub(super) fn open(conn: &Connection, task: &str, prompt: &str, now: &str) -> Result<(), AppError> {
    let tx = conn.unchecked_transaction().map_err(|_| AppError::Storage)?;
    tx.execute(
        "UPDATE turns SET state = 'INTERRUPTED', ended_at = ?2 WHERE task_id = ?1 AND state = 'IN_PROGRESS'",
        params![task, now],
    )
    .map_err(|_| AppError::Storage)?;
    tx.execute(
        "INSERT INTO turns (task_id, state, prompt, started_at) VALUES (?1, 'IN_PROGRESS', ?2, ?3)",
        params![task, prompt, now],
    )
    .map_err(|_| AppError::Storage)?;
    tx.commit().map_err(|_| AppError::Storage)
}

/// Closes the turn in progress. A reply makes it `COMPLETED`, no reply makes it `INTERRUPTED`. True when one closed.
pub(super) fn close(conn: &Connection, task: &str, reply: Option<&str>, now: &str) -> Result<bool, AppError> {
    let state = if reply.is_some() { TurnState::Completed } else { TurnState::Interrupted };
    let changed = conn
        .execute(
            "UPDATE turns SET state = ?2, reply = ?3, ended_at = ?4 WHERE task_id = ?1 AND state = 'IN_PROGRESS'",
            params![task, state.as_str(), reply.unwrap_or_default(), now],
        )
        .map_err(|_| AppError::Storage)?;
    Ok(changed > 0)
}

pub(super) fn count_finished(conn: &Connection, task: &str) -> Result<usize, AppError> {
    let n: i64 = conn
        .query_row("SELECT count(*) FROM turns WHERE task_id = ?1 AND state <> 'IN_PROGRESS'", params![task], |r| {
            r.get(0)
        })
        .map_err(|_| AppError::Storage)?;
    Ok(usize::try_from(n).unwrap_or(0))
}

pub(super) fn list(conn: &Connection, task: &str) -> Result<Vec<TurnRow>, AppError> {
    let rows = conn
        .prepare("SELECT id, state, prompt, reply, started_at, ended_at FROM turns WHERE task_id = ?1 ORDER BY id")
        // no-mut: query_map needs &mut Statement
        .and_then(|mut stmt| {
            stmt.query_map(params![task], |r| {
                let state: String = r.get(1)?;
                let ended: String = r.get(5)?;
                Ok(TurnRow {
                    id: r.get(0)?,
                    state: TurnState::parse(&state).ok_or(rusqlite::Error::InvalidQuery)?,
                    prompt: r.get(2)?,
                    reply: r.get(3)?,
                    started_at: r.get(4)?,
                    ended_at: if ended.is_empty() { None } else { Some(ended) },
                })
            })?
            .collect::<Result<Vec<_>, _>>()
        });
    rows.map_err(|_| AppError::Storage)
}
