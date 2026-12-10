//! The end of an interaction: expire, cancel, the card message, and the cards of ended rows that still show buttons.
//! A card with a live message has `message_ref` and `cleared = 0`. The mark sets `cleared = 1`.

use super::SqliteStore;
use super::interactions::{COLS, row};
use lobstah_core::channel::ids::{ChannelName, MessageId};
use lobstah_tasks::{AppError, ChannelInteractionEnds, InteractionRow};
use rusqlite::{OptionalExtension, params};

/// A card is taken only if it ended within this window (10 minutes). Older ended cards keep their buttons.
pub const ENDED_WINDOW_MS: i64 = 600_000;
/// The `choice` marker of a card that moved to the terminal. A cancelled row never reads `choice`.
const HANDOVER_MARK: i64 = -1;
/// The most cards one call takes. The rest wait for the next call.
const TAKE_LIMIT: i64 = 3;

fn storage<T>(r: rusqlite::Result<T>) -> Result<T, AppError> {
    r.map_err(|_| AppError::Storage)
}

impl ChannelInteractionEnds for SqliteStore {
    fn interaction_expire_due(&self, channel: &ChannelName, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'expired', resolved_at = ?1
                   WHERE state = 'pending' AND expires_at <= ?1 AND channel = ?2";
        storage(conn.execute(sql, params![now_ms, channel.as_str()]))
    }

    fn interaction_cancel_task(&self, channel: &ChannelName, task_id: &str, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'cancelled', resolved_at = ?2
                   WHERE task_id = ?1 AND state = 'pending' AND channel = ?3";
        storage(conn.execute(sql, params![task_id, now_ms, channel.as_str()]))
    }

    fn interaction_cancel_all(&self, channel: &ChannelName, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'cancelled', resolved_at = ?1, message_ref = NULL
                   WHERE state = 'pending' AND channel = ?2";
        storage(conn.execute(sql, params![now_ms, channel.as_str()]))
    }

    fn interaction_set_message(&self, id: i64, message: &MessageId) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET message_ref = ?2 WHERE id = ?1";
        storage(conn.execute(sql, params![id, message.as_str()])).map(|_| ())
    }

    fn interaction_row_card(&self, channel: &ChannelName, row_id: i64) -> Result<Option<(i64, String)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT interaction_id, keyboard FROM channel_outbox
                   WHERE id = ?1 AND channel = ?2 AND interaction_id IS NOT NULL AND keyboard IS NOT NULL";
        storage(conn.query_row(sql, params![row_id, channel.as_str()], |r| Ok((r.get(0)?, r.get(1)?))).optional())
    }

    fn interaction_pending_card(
        &self,
        channel: &ChannelName,
        id: i64,
    ) -> Result<Option<(String, String, i64)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT task_id, session_id, created_at FROM interactions
                   WHERE id = ?1 AND channel = ?2 AND state = 'pending'";
        let found = conn.query_row(sql, params![id, channel.as_str()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
        storage(found.optional())
    }

    fn interaction_hand_over(&self, id: i64, now_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'cancelled', resolved_at = ?2, choice = ?3
                   WHERE id = ?1 AND state = 'pending'";
        Ok(storage(conn.execute(sql, params![id, now_ms, HANDOVER_MARK]))? == 1)
    }

    fn interaction_take_ended(&self, channel: &ChannelName, now_ms: i64) -> Result<Vec<InteractionRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let expire = "UPDATE interactions SET state = 'expired', resolved_at = ?1
                      WHERE state = 'pending' AND expires_at <= ?1 AND channel = ?2";
        storage(conn.execute(expire, params![now_ms, channel.as_str()]))?;
        let handover = "CASE WHEN state = 'cancelled' AND choice = -1 THEN 'handover' ELSE state END";
        let cols = COLS.replacen("state,", &format!("{handover},"), 1);
        let sql = format!(
            "SELECT {cols} FROM interactions
             WHERE state IN ('cancelled', 'expired') AND message_ref IS NOT NULL AND cleared = 0 AND resolved_at >= ?1
               AND channel = ?3
             ORDER BY id LIMIT ?2"
        );
        let mut stmt = storage(conn.prepare(&sql))?; // no-mut: query_map needs a mutable statement
        let since = now_ms.saturating_sub(ENDED_WINDOW_MS);
        let found = stmt.query_map(params![since, TAKE_LIMIT, channel.as_str()], row);
        let found = storage(found.and_then(Iterator::collect::<Result<Vec<_>, _>>))?;
        let mark = "UPDATE interactions SET cleared = 1 WHERE id = ?1 AND cleared = 0 AND message_ref = ?2";
        let mut taken = Vec::new(); // no-mut: filled by the loop
        for one in found {
            let Some(message) = one.message.as_ref() else { continue };
            if storage(conn.execute(mark, params![one.id, message.as_str()]))? == 1 {
                taken.push(one);
            }
        }
        Ok(taken)
    }
}
