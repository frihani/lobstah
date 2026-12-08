//! Cards of ended interactions: which still show buttons, and the one-time mark that they were cleared.
//! A card with a live message has a positive `message_id`. The mark is the same id made negative.

use super::SqliteStore;
use crate::InteractionRow;
use lobstah_tasks::AppError;
use rusqlite::params;

/// A card is taken only if it ended within this window (10 minutes). Older ended cards keep their buttons.
pub const ENDED_WINDOW_MS: i64 = 600_000;
/// The most cards one call takes. The rest wait for the next call.
pub const TAKE_LIMIT: i64 = 3;

impl SqliteStore {
    /// Expires the pending rows past their time, then takes up to [`TAKE_LIMIT`] cancelled or expired cards whose
    /// message was not yet marked and that ended within [`ENDED_WINDOW_MS`]. Each row is returned once: the mark is
    /// one conditional update, so a second call finds nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_take_ended(&self, now_ms: i64) -> Result<Vec<InteractionRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let expire =
            "UPDATE interactions SET state = 'expired', resolved_at = ?1 WHERE state = 'pending' AND expires_at <= ?1";
        conn.execute(expire, [now_ms]).map_err(|_| AppError::Storage)?;
        let sql = "SELECT id, task_id, session_id, kind, state, answer, chat_id, thread_id, message_id, expires_at
                   FROM interactions WHERE state IN ('cancelled', 'expired') AND message_id > 0 AND resolved_at >= ?1
                   ORDER BY id LIMIT ?2";
        // no-mut: query_map needs a mutable statement
        let mut stmt = conn.prepare(sql).map_err(|_| AppError::Storage)?;
        let found = stmt
            .query_map(params![now_ms.saturating_sub(ENDED_WINDOW_MS), TAKE_LIMIT], |r| {
                Ok(InteractionRow {
                    id: r.get(0)?,
                    task_id: r.get(1)?,
                    session_id: r.get(2)?,
                    kind: r.get(3)?,
                    state: r.get(4)?,
                    answer: r.get(5)?,
                    chat_id: r.get(6)?,
                    thread_id: r.get(7)?,
                    message_id: r.get(8)?,
                    expires_at: r.get(9)?,
                })
            })
            .and_then(Iterator::collect::<Result<Vec<_>, _>>)
            .map_err(|_| AppError::Storage)?;
        let mark = "UPDATE interactions SET message_id = -message_id WHERE id = ?1 AND message_id = ?2";
        let mut taken = Vec::new(); // no-mut: filled by the loop
        for row in found {
            let Some(message) = row.message_id else { continue };
            if conn.execute(mark, params![row.id, message]).map_err(|_| AppError::Storage)? == 1 {
                taken.push(row);
            }
        }
        Ok(taken)
    }
}
