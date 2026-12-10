//! The `interactions` table: one row per permission, question or plan request of Claude (TELEGRAM_PLAN slice T7a).
//!
//! A row is `pending` until one conditional update resolves it (first response wins), or it is `cancelled` or
//! `expired`. `summary` is local only. No function here logs.

use super::SqliteStore;
use super::channel_cols as cols;
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::{AreaId, ChannelName, ThreadId};
use lobstah_tasks::{AppError, ChannelInteractions, InteractionRow, NewInteraction};
use rusqlite::{Connection, OptionalExtension, params};

pub(super) const COLS: &str =
    "id, task_id, session_id, kind, state, answer, area_ref, thread_ref, message_ref, cleared, expires_at";

pub(super) fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<InteractionRow> {
    Ok(InteractionRow {
        id: r.get(0)?,
        task_id: r.get(1)?,
        session_id: r.get(2)?,
        kind: r.get(3)?,
        state: r.get(4)?,
        answer: r.get(5)?,
        area: cols::area_opt(r, 6)?,
        thread: cols::thread_opt(r, 7)?,
        message: cols::message_opt(r, 8)?,
        cleared: r.get::<_, i64>(9)? != 0,
        expires_at: r.get(10)?,
    })
}

fn storage<T>(r: rusqlite::Result<T>) -> Result<T, AppError> {
    r.map_err(|_| AppError::Storage)
}

/// The text of an optional area, empty for none. The columns bind none as the empty text.
fn area_text(a: Option<&AreaId>) -> &str {
    a.map_or("", AreaId::as_str)
}

fn thread_text(t: Option<&ThreadId>) -> &str {
    t.map_or("", ThreadId::as_str)
}

/// A pending row past its expiry becomes `expired`.
fn expire_late(conn: &Connection, id: i64, now_ms: i64) -> Result<(), AppError> {
    let late = "UPDATE interactions SET state = 'expired', resolved_at = ?2
                WHERE id = ?1 AND state = 'pending' AND expires_at <= ?2";
    storage(conn.execute(late, params![id, now_ms])).map(|_| ())
}

impl SqliteStore {
    /// Makes an interaction of a kind and queues one outbox row, in one transaction. With `ended` the row is
    /// `cancelled` at once. The keyboard from `keyboard_of` makes the outbox row a card linked to the interaction.
    fn make_interaction(
        &self,
        kind: &str,
        new: &NewInteraction<'_>,
        payload: Option<&str>,
        text: &Outgoing,
        ended: bool,
        keyboard_of: impl FnOnce(i64) -> Option<String>,
    ) -> Result<i64, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = super::write_tx::write_tx(&conn)?;
        let sql = "INSERT INTO interactions
                   (task_id, session_id, kind, summary, payload, state, channel, area_ref, thread_ref, created_at, expires_at, resolved_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)";
        let (state, resolved) = if ended { ("cancelled", Some(new.now_ms)) } else { ("pending", None) };
        let made = params![
            new.task_id,
            new.session_id,
            kind,
            text.as_str(),
            payload,
            state,
            new.channel.as_str(),
            area_text(new.area),
            thread_text(new.thread),
            new.now_ms,
            new.expires_at,
            resolved
        ];
        storage(tx.execute(sql, made))?;
        let id = tx.last_insert_rowid();
        let keyboard = keyboard_of(id);
        let card = "INSERT INTO channel_outbox (task_id, kind, text, channel, area_ref, thread_ref, keyboard, interaction_id, event_key, alert, created_at)
                    VALUES (NULL, 'message', ?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)";
        let link = keyboard.as_ref().map(|_| id);
        let key = format!("{kind}:{id}");
        let queued = params![
            text.as_str(),
            new.channel.as_str(),
            area_text(new.area),
            thread_text(new.thread),
            keyboard,
            link,
            key,
            new.now_ms
        ];
        storage(tx.execute(card, queued))?;
        storage(tx.commit())?;
        Ok(id)
    }
}

impl ChannelInteractions for SqliteStore {
    fn interaction_open_permission(
        &self,
        new: &NewInteraction<'_>,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError> {
        self.make_interaction("permission", new, None, text, false, |id| Some(keyboard_of(id)))
    }

    fn interaction_note_permission(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.make_interaction("permission", new, None, text, true, |_| None)
    }

    fn interaction_open_question(
        &self,
        new: &NewInteraction<'_>,
        payload: &str,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError> {
        self.make_interaction("question", new, Some(payload), text, false, |id| Some(keyboard_of(id)))
    }

    fn interaction_note_question(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.make_interaction("question", new, None, text, true, |_| None)
    }

    fn interaction_open_plan(
        &self,
        new: &NewInteraction<'_>,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError> {
        self.make_interaction("plan", new, None, text, false, |id| Some(keyboard_of(id)))
    }

    fn interaction_note_plan(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.make_interaction("plan", new, None, text, true, |_| None)
    }

    fn interaction(&self, channel: &ChannelName, id: i64) -> Result<Option<InteractionRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!("SELECT {COLS} FROM interactions WHERE id = ?1 AND channel = ?2");
        storage(conn.query_row(&sql, params![id, channel.as_str()], row).optional())
    }

    fn interaction_resolve(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'resolved', answer = ?2, resolved_by = ?3, resolved_at = ?4
                   WHERE id = ?1 AND state = 'pending' AND expires_at > ?4";
        let won = storage(conn.execute(sql, params![id, answer, by, now_ms]))?;
        if won == 0 {
            expire_late(&conn, id, now_ms)?;
        }
        Ok(won > 0)
    }

    fn interaction_resolve_plan(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError> {
        if answer != "allow" && answer != "deny" {
            return Ok(false);
        }
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'resolved', answer = ?2, resolved_by = ?3, resolved_at = ?4
                   WHERE id = ?1 AND kind = 'plan' AND state = 'pending' AND expires_at > ?4";
        let won = storage(conn.execute(sql, params![id, answer, by, now_ms]))?;
        if won == 0 {
            expire_late(&conn, id, now_ms)?;
        }
        Ok(won > 0)
    }

    fn interaction_option_count(&self, id: i64) -> Result<Option<i64>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT json_array_length(payload) FROM interactions WHERE id = ?1 AND kind = 'question'";
        let found = conn.query_row(sql, [id], |r| r.get::<_, Option<i64>>(0)).optional();
        found.map(Option::flatten).map_err(|_| AppError::Storage)
    }

    fn interaction_choice(&self, id: i64) -> Result<Option<i64>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT choice FROM interactions WHERE id = ?1 AND kind = 'question' AND state = 'resolved'";
        let found = conn.query_row(sql, [id], |r| r.get::<_, Option<i64>>(0)).optional();
        found.map(Option::flatten).map_err(|_| AppError::Storage)
    }

    fn interaction_resolve_choice(&self, id: i64, index: i64, by: &str, now_ms: i64) -> Result<bool, AppError> {
        let count = self.interaction_option_count(id)?.unwrap_or(0);
        if index < 0 || index >= count {
            return Ok(false);
        }
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'resolved', choice = ?2, resolved_by = ?3, resolved_at = ?4
                   WHERE id = ?1 AND kind = 'question' AND state = 'pending' AND expires_at > ?4";
        let won = storage(conn.execute(sql, params![id, index, by, now_ms]))?;
        if won == 0 {
            expire_late(&conn, id, now_ms)?;
        }
        Ok(won > 0)
    }
}
