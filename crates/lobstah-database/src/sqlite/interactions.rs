//! The `interactions` table: one row per permission request of Claude (TELEGRAM_PLAN slice T7a).
//!
//! A row is `pending` until one conditional update resolves it (first response wins), or it is `cancelled` or
//! `expired`. `summary` is local only. No function here logs.

use super::SqliteStore;
use lobstah_core::telegram::Outgoing;
use lobstah_tasks::AppError;
use rusqlite::{OptionalExtension, params};

/// One interaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InteractionRow {
    pub id: i64,
    pub task_id: String,
    pub session_id: String,
    pub kind: String,
    pub state: String,
    pub answer: Option<String>,
    pub chat_id: i64,
    pub thread_id: i64,
    pub message_id: Option<i64>,
    pub expires_at: i64,
}

const COLS: &str = "id, task_id, session_id, kind, state, answer, chat_id, thread_id, message_id, expires_at";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<InteractionRow> {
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
}

/// What to store for a new permission request.
pub struct NewPermission<'a> {
    pub task_id: &'a str,
    pub session_id: &'a str,
    pub chat_id: i64,
    pub thread_id: i64,
    pub now_ms: i64,
    pub expires_at: i64,
}

impl SqliteStore {
    /// The thread of the task's topic, when it has an open one.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_topic_thread(&self, task_id: &str) -> Result<Option<(i64, i64)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT chat_id, thread_id FROM telegram_topics WHERE task_id = ?1 AND closed = 0";
        conn.query_row(sql, [task_id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(|_| AppError::Storage)
    }

    /// Makes a pending permission interaction and queues its card in one transaction. `text` is redacted and
    /// `keyboard` is compact JSON, built by the caller from the new id through `keyboard_of`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    pub fn interaction_open_permission(
        &self,
        new: &NewPermission<'_>,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError> {
        let mut conn = self.conn.lock().map_err(|_| AppError::Storage)?; // no-mut: a transaction needs &mut
        let tx = conn.transaction().map_err(|_| AppError::Storage)?;
        let sql =
            "INSERT INTO interactions (task_id, session_id, kind, summary, chat_id, thread_id, created_at, expires_at)
                   VALUES (?1, ?2, 'permission', ?3, ?4, ?5, ?6, ?7)";
        let made =
            params![new.task_id, new.session_id, text.as_str(), new.chat_id, new.thread_id, new.now_ms, new.expires_at];
        tx.execute(sql, made).map_err(|_| AppError::Storage)?;
        let id = tx.last_insert_rowid();
        let card = "INSERT INTO telegram_outbox (task_id, kind, text, chat_id, thread_id, keyboard, interaction_id, event_key, alert, created_at)
                    VALUES (NULL, 'message', ?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)";
        let key = format!("permission:{id}");
        let queued = params![text.as_str(), new.chat_id, new.thread_id, keyboard_of(id), id, key, new.now_ms];
        tx.execute(card, queued).map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(id)
    }

    /// Records a permission request that was shown in the terminal: the row is `cancelled` at once and one plain
    /// message is queued, with no keyboard and no interaction link, so no tap can match it.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    pub fn interaction_note_permission(&self, new: &NewPermission<'_>, text: &Outgoing) -> Result<i64, AppError> {
        let mut conn = self.conn.lock().map_err(|_| AppError::Storage)?; // no-mut: a transaction needs &mut
        let tx = conn.transaction().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO interactions (task_id, session_id, kind, summary, state, chat_id, thread_id, created_at, expires_at, resolved_at)
                   VALUES (?1, ?2, 'permission', ?3, 'cancelled', ?4, ?5, ?6, ?7, ?6)";
        let made =
            params![new.task_id, new.session_id, text.as_str(), new.chat_id, new.thread_id, new.now_ms, new.expires_at];
        tx.execute(sql, made).map_err(|_| AppError::Storage)?;
        let id = tx.last_insert_rowid();
        let note = "INSERT INTO telegram_outbox (task_id, kind, text, chat_id, thread_id, keyboard, interaction_id, event_key, alert, created_at)
                    VALUES (NULL, 'message', ?1, ?2, ?3, NULL, NULL, ?4, 1, ?5)";
        let key = format!("permission:{id}");
        tx.execute(note, params![text.as_str(), new.chat_id, new.thread_id, key, new.now_ms])
            .map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(id)
    }

    /// Makes a pending question interaction and queues its card in one transaction. `payload` is the options JSON as
    /// received and stays local. `keyboard_of` builds the compact keyboard JSON from the new id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    pub fn interaction_open_question(
        &self,
        new: &NewPermission<'_>,
        payload: &str,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError> {
        let mut conn = self.conn.lock().map_err(|_| AppError::Storage)?; // no-mut: a transaction needs &mut
        let tx = conn.transaction().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO interactions (task_id, session_id, kind, summary, payload, chat_id, thread_id, created_at, expires_at)
                   VALUES (?1, ?2, 'question', ?3, ?4, ?5, ?6, ?7, ?8)";
        let made = params![
            new.task_id,
            new.session_id,
            text.as_str(),
            payload,
            new.chat_id,
            new.thread_id,
            new.now_ms,
            new.expires_at
        ];
        tx.execute(sql, made).map_err(|_| AppError::Storage)?;
        let id = tx.last_insert_rowid();
        let card = "INSERT INTO telegram_outbox (task_id, kind, text, chat_id, thread_id, keyboard, interaction_id, event_key, alert, created_at)
                    VALUES (NULL, 'message', ?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)";
        let key = format!("question:{id}");
        let queued = params![text.as_str(), new.chat_id, new.thread_id, keyboard_of(id), id, key, new.now_ms];
        tx.execute(card, queued).map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(id)
    }

    /// Records a question that Claude shows in the terminal: the row is `cancelled` at once and one plain message is
    /// queued, with no keyboard and no interaction link.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    pub fn interaction_note_question(&self, new: &NewPermission<'_>, text: &Outgoing) -> Result<i64, AppError> {
        let mut conn = self.conn.lock().map_err(|_| AppError::Storage)?; // no-mut: a transaction needs &mut
        let tx = conn.transaction().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO interactions (task_id, session_id, kind, summary, state, chat_id, thread_id, created_at, expires_at, resolved_at)
                   VALUES (?1, ?2, 'question', ?3, 'cancelled', ?4, ?5, ?6, ?7, ?6)";
        let made =
            params![new.task_id, new.session_id, text.as_str(), new.chat_id, new.thread_id, new.now_ms, new.expires_at];
        tx.execute(sql, made).map_err(|_| AppError::Storage)?;
        let id = tx.last_insert_rowid();
        let note = "INSERT INTO telegram_outbox (task_id, kind, text, chat_id, thread_id, keyboard, interaction_id, event_key, alert, created_at)
                    VALUES (NULL, 'message', ?1, ?2, ?3, NULL, NULL, ?4, 1, ?5)";
        let key = format!("question:{id}");
        tx.execute(note, params![text.as_str(), new.chat_id, new.thread_id, key, new.now_ms])
            .map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(id)
    }

    /// Makes a pending plan interaction and queues its card in one transaction. The card text is redacted and cut.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    pub fn interaction_open_plan(
        &self,
        new: &NewPermission<'_>,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError> {
        let mut conn = self.conn.lock().map_err(|_| AppError::Storage)?; // no-mut: a transaction needs &mut
        let tx = conn.transaction().map_err(|_| AppError::Storage)?;
        let sql =
            "INSERT INTO interactions (task_id, session_id, kind, summary, chat_id, thread_id, created_at, expires_at)
                   VALUES (?1, ?2, 'plan', ?3, ?4, ?5, ?6, ?7)";
        let made =
            params![new.task_id, new.session_id, text.as_str(), new.chat_id, new.thread_id, new.now_ms, new.expires_at];
        tx.execute(sql, made).map_err(|_| AppError::Storage)?;
        let id = tx.last_insert_rowid();
        let card = "INSERT INTO telegram_outbox (task_id, kind, text, chat_id, thread_id, keyboard, interaction_id, event_key, alert, created_at)
                    VALUES (NULL, 'message', ?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)";
        let key = format!("plan:{id}");
        let queued = params![text.as_str(), new.chat_id, new.thread_id, keyboard_of(id), id, key, new.now_ms];
        tx.execute(card, queued).map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(id)
    }

    /// Records a plan that Claude shows in the terminal: the row is `cancelled` at once and one plain message is
    /// queued, with no keyboard and no interaction link.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    pub fn interaction_note_plan(&self, new: &NewPermission<'_>, text: &Outgoing) -> Result<i64, AppError> {
        let mut conn = self.conn.lock().map_err(|_| AppError::Storage)?; // no-mut: a transaction needs &mut
        let tx = conn.transaction().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO interactions (task_id, session_id, kind, summary, state, chat_id, thread_id, created_at, expires_at, resolved_at)
                   VALUES (?1, ?2, 'plan', ?3, 'cancelled', ?4, ?5, ?6, ?7, ?6)";
        let made =
            params![new.task_id, new.session_id, text.as_str(), new.chat_id, new.thread_id, new.now_ms, new.expires_at];
        tx.execute(sql, made).map_err(|_| AppError::Storage)?;
        let id = tx.last_insert_rowid();
        let note = "INSERT INTO telegram_outbox (task_id, kind, text, chat_id, thread_id, keyboard, interaction_id, event_key, alert, created_at)
                    VALUES (NULL, 'message', ?1, ?2, ?3, NULL, NULL, ?4, 1, ?5)";
        let key = format!("plan:{id}");
        tx.execute(note, params![text.as_str(), new.chat_id, new.thread_id, key, new.now_ms])
            .map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)?;
        Ok(id)
    }

    /// Resolves a pending plan with `allow` or `deny`. The update is bound to the kind `plan`, so a tap can never
    /// resolve another kind. Any other answer is refused before a write. Returns whether this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_resolve_plan(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError> {
        if answer != "allow" && answer != "deny" {
            return Ok(false);
        }
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'resolved', answer = ?2, resolved_by = ?3, resolved_at = ?4
                   WHERE id = ?1 AND kind = 'plan' AND state = 'pending' AND expires_at > ?4";
        let won = conn.execute(sql, params![id, answer, by, now_ms]).map_err(|_| AppError::Storage)?;
        if won == 0 {
            let late = "UPDATE interactions SET state = 'expired', resolved_at = ?2
                        WHERE id = ?1 AND state = 'pending' AND expires_at <= ?2";
            conn.execute(late, params![id, now_ms]).map_err(|_| AppError::Storage)?;
        }
        Ok(won > 0)
    }

    /// The number of stored options of a question row. `None` for another kind, a missing row or no payload.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_option_count(&self, id: i64) -> Result<Option<i64>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT json_array_length(payload) FROM interactions WHERE id = ?1 AND kind = 'question'";
        let found = conn.query_row(sql, [id], |r| r.get::<_, Option<i64>>(0)).optional();
        found.map(Option::flatten).map_err(|_| AppError::Storage)
    }

    /// The chosen option index of a resolved question row.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_choice(&self, id: i64) -> Result<Option<i64>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT choice FROM interactions WHERE id = ?1 AND kind = 'question' AND state = 'resolved'";
        let found = conn.query_row(sql, [id], |r| r.get::<_, Option<i64>>(0)).optional();
        found.map(Option::flatten).map_err(|_| AppError::Storage)
    }

    /// Resolves a pending question with the option at `index`. An index outside the stored options is refused before
    /// any write. The same conditional update as `interaction_resolve` decides. Returns whether this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_resolve_choice(&self, id: i64, index: i64, by: &str, now_ms: i64) -> Result<bool, AppError> {
        let count = self.interaction_option_count(id)?.unwrap_or(0);
        if index < 0 || index >= count {
            return Ok(false);
        }
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'resolved', choice = ?2, resolved_by = ?3, resolved_at = ?4
                   WHERE id = ?1 AND kind = 'question' AND state = 'pending' AND expires_at > ?4";
        let won = conn.execute(sql, params![id, index, by, now_ms]).map_err(|_| AppError::Storage)?;
        if won == 0 {
            let late = "UPDATE interactions SET state = 'expired', resolved_at = ?2
                        WHERE id = ?1 AND state = 'pending' AND expires_at <= ?2";
            conn.execute(late, params![id, now_ms]).map_err(|_| AppError::Storage)?;
        }
        Ok(won > 0)
    }

    /// The interaction, in any state.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction(&self, id: i64) -> Result<Option<InteractionRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!("SELECT {COLS} FROM interactions WHERE id = ?1");
        conn.query_row(&sql, [id], row).optional().map_err(|_| AppError::Storage)
    }

    /// Resolves a pending interaction. One conditional update decides: it wins only while the row is `pending` and
    /// `now_ms` is before `expires_at`. A loser changes nothing, except that a pending row past its expiry becomes
    /// `expired`. Returns whether this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_resolve(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'resolved', answer = ?2, resolved_by = ?3, resolved_at = ?4
                   WHERE id = ?1 AND state = 'pending' AND expires_at > ?4";
        let won = conn.execute(sql, params![id, answer, by, now_ms]).map_err(|_| AppError::Storage)?;
        if won == 0 {
            let late = "UPDATE interactions SET state = 'expired', resolved_at = ?2
                        WHERE id = ?1 AND state = 'pending' AND expires_at <= ?2";
            conn.execute(late, params![id, now_ms]).map_err(|_| AppError::Storage)?;
        }
        Ok(won > 0)
    }

    /// Marks every pending interaction past its expiry `expired`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_expire_due(&self, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql =
            "UPDATE interactions SET state = 'expired', resolved_at = ?1 WHERE state = 'pending' AND expires_at <= ?1";
        conn.execute(sql, [now_ms]).map_err(|_| AppError::Storage)
    }

    /// Marks the pending interactions of one task `cancelled` and returns how many.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_cancel_task(&self, task_id: &str, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql =
            "UPDATE interactions SET state = 'cancelled', resolved_at = ?2 WHERE task_id = ?1 AND state = 'pending'";
        conn.execute(sql, params![task_id, now_ms]).map_err(|_| AppError::Storage)
    }

    /// Marks every pending interaction `cancelled`. The daemon calls it at start: a waiting hook died or lost its daemon.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_cancel_all(&self, now_ms: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE interactions SET state = 'cancelled', resolved_at = ?1 WHERE state = 'pending'";
        conn.execute(sql, [now_ms]).map_err(|_| AppError::Storage)
    }

    /// Stores the id of the message that shows the card.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_set_message(&self, id: i64, message_id: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("UPDATE interactions SET message_id = ?2 WHERE id = ?1", params![id, message_id])
            .map(|_| ())
            .map_err(|_| AppError::Storage)
    }

    /// The keyboard of the queued row of an interaction, when it has one.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn interaction_row_card(&self, row_id: i64) -> Result<Option<(i64, String)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT interaction_id, keyboard FROM telegram_outbox
                   WHERE id = ?1 AND interaction_id IS NOT NULL AND keyboard IS NOT NULL";
        conn.query_row(sql, [row_id], |r| Ok((r.get(0)?, r.get(1)?))).optional().map_err(|_| AppError::Storage)
    }
}
