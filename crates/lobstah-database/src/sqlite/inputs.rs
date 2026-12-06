//! The `queued_inputs` and `injection_markers` tables (SPEC 22, 23, 39).

use super::SqliteStore;
use lobstah_core::ids::TaskId;
use lobstah_tasks::{AppError, DELIVERED_KEPT, InputStore, MarkerRow, QueuedInput};
use rusqlite::{OptionalExtension, params};

fn count(raw: i64) -> usize {
    usize::try_from(raw).unwrap_or(0)
}

impl InputStore for SqliteStore {
    fn queue_input(
        &self,
        task: &TaskId,
        text: &str,
        source: &str,
        now: &str,
        max: usize,
    ) -> Result<Option<(i64, usize)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = conn.unchecked_transaction().map_err(|_| AppError::Storage)?;
        let pending: i64 = tx
            .query_row(
                "SELECT count(*) FROM queued_inputs WHERE task_id = ?1 AND state = 'QUEUED'",
                params![task.as_str()],
                |r| r.get(0),
            )
            .map_err(|_| AppError::Storage)?;
        if count(pending) >= max {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO queued_inputs (task_id, text, source, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![task.as_str(), text, source, now],
        )
        .map_err(|_| AppError::Storage)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(Some((id, count(pending) + 1)))
    }

    fn next_input(&self, task: &TaskId) -> Result<Option<QueuedInput>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.query_row(
            "SELECT id, text, source FROM queued_inputs WHERE task_id = ?1 AND state = 'QUEUED' ORDER BY id LIMIT 1",
            params![task.as_str()],
            |r| Ok(QueuedInput { id: r.get(0)?, text: r.get(1)?, source: r.get(2)? }),
        )
        .optional()
        .map_err(|_| AppError::Storage)
    }

    fn claim_input(&self, task: &TaskId, id: i64, now: &str) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = conn.unchecked_transaction().map_err(|_| AppError::Storage)?;
        let changed = tx
            .execute(
                "UPDATE queued_inputs SET state = 'DELIVERED', delivered_at = ?1 \
                 WHERE id = ?2 AND task_id = ?3 AND state = 'QUEUED'",
                params![now, id, task.as_str()],
            )
            .map_err(|_| AppError::Storage)?;
        let kept = i64::try_from(DELIVERED_KEPT).unwrap_or(20);
        tx.execute(
            "DELETE FROM queued_inputs WHERE task_id = ?1 AND state = 'DELIVERED' AND id NOT IN \
             (SELECT id FROM queued_inputs WHERE task_id = ?1 AND state = 'DELIVERED' ORDER BY id DESC LIMIT ?2)",
            params![task.as_str(), kept],
        )
        .map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(changed > 0)
    }

    fn requeue_input(&self, task: &TaskId, id: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute(
            "UPDATE queued_inputs SET state = 'QUEUED', delivered_at = '' \
             WHERE id = ?1 AND task_id = ?2 AND state = 'DELIVERED'",
            params![id, task.as_str()],
        )
        .map(|n| n > 0)
        .map_err(|_| AppError::Storage)
    }

    fn pending_inputs(&self, task: &TaskId) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.query_row(
            "SELECT count(*) FROM queued_inputs WHERE task_id = ?1 AND state = 'QUEUED'",
            params![task.as_str()],
            |r| r.get(0),
        )
        .map(count)
        .map_err(|_| AppError::Storage)
    }

    fn add_marker(&self, task: &TaskId, text: &str, source: &str, now: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute(
            "INSERT INTO injection_markers (task_id, prompt_text, source, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![task.as_str(), text, source, now],
        )
        .map(|_| ())
        .map_err(|_| AppError::Storage)
    }

    fn markers(&self, task: &TaskId) -> Result<Vec<MarkerRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.prepare("SELECT id, prompt_text, source, created_at FROM injection_markers WHERE task_id = ?1 ORDER BY id")
            // no-mut: query_map needs &mut Statement
            .and_then(|mut stmt| {
                stmt.query_map(params![task.as_str()], |r| {
                    Ok(MarkerRow { id: r.get(0)?, text: r.get(1)?, source: r.get(2)?, created_at: r.get(3)? })
                })?
                .collect::<Result<Vec<_>, _>>()
            })
            .map_err(|_| AppError::Storage)
    }

    fn remove_marker(&self, id: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("DELETE FROM injection_markers WHERE id = ?1", params![id])
            .map(|_| ())
            .map_err(|_| AppError::Storage)
    }
}
