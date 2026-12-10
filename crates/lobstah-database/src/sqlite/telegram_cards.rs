//! The `channel_cards` table: inline-button cards (TELEGRAM_PLAN slice T6).
//!
//! A card is `open` until one tap (`used`) or a replacement (`cancelled`). `take` is one atomic update.
//! `payload` is local only and never sent. The outbox row of a card holds the keyboard.

use super::SqliteStore;
use super::refs::{self, Ref};
use lobstah_tasks::AppError;
use rusqlite::{OptionalExtension, params};

/// One card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardRow {
    pub id: i64,
    pub task_id: String,
    pub kind: String,
    pub chat_id: i64,
    pub thread_id: i64,
    pub message_id: Option<i64>,
    pub payload: String,
    pub state: String,
    pub created_at: i64,
}

const COLS: &str = "id, task_id, kind, area_ref, thread_ref, message_ref, payload, state, created_at";

fn card(r: &rusqlite::Row<'_>) -> rusqlite::Result<CardRow> {
    Ok(CardRow {
        id: r.get(0)?,
        task_id: r.get(1)?,
        kind: r.get(2)?,
        chat_id: refs::col(r, 3)?,
        thread_id: refs::col(r, 4)?,
        message_id: refs::col_opt(r, 5)?,
        payload: r.get(6)?,
        state: r.get(7)?,
        created_at: r.get(8)?,
    })
}

impl SqliteStore {
    /// Makes an open card with no message id yet and returns its id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    pub fn telegram_card_create(
        &self,
        task_id: &str,
        kind: &str,
        chat_id: i64,
        thread_id: i64,
        payload: &str,
        now_ms: i64,
    ) -> Result<i64, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_cards (task_id, kind, area_ref, thread_ref, payload, created_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
        conn.execute(sql, params![task_id, kind, Ref(chat_id), Ref(thread_id), payload, now_ms])
            .map_err(|_| AppError::Storage)?;
        Ok(conn.last_insert_rowid())
    }

    /// Stores the id of the message that shows the card.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_card_set_message(&self, id: i64, message_id: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute("UPDATE channel_cards SET message_ref = ?2 WHERE id = ?1", params![id, Ref(message_id)])
            .map(|_| ())
            .map_err(|_| AppError::Storage)
    }

    /// The card, in any state.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_card(&self, id: i64) -> Result<Option<CardRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!("SELECT {COLS} FROM channel_cards WHERE id = ?1");
        conn.query_row(&sql, [id], card).optional().map_err(|_| AppError::Storage)
    }

    /// Moves an `open` card to `used` and returns it, only when the chat, thread and message match.
    /// A second take, or a take for another message, returns nothing and changes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_card_take(
        &self,
        id: i64,
        chat_id: i64,
        thread_id: i64,
        message_id: i64,
    ) -> Result<Option<CardRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "UPDATE channel_cards SET state = 'used'
             WHERE id = ?1 AND state = 'open' AND area_ref = ?2 AND thread_ref = ?3 AND message_ref = ?4
             RETURNING {COLS}"
        );
        conn.query_row(&sql, params![id, Ref(chat_id), Ref(thread_id), Ref(message_id)], card)
            .optional()
            .map_err(|_| AppError::Storage)
    }

    /// The newest open card of a task and kind.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_card_latest_open(&self, task_id: &str, kind: &str) -> Result<Option<CardRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "SELECT {COLS} FROM channel_cards WHERE task_id = ?1 AND kind = ?2 AND state = 'open'
             ORDER BY id DESC LIMIT 1"
        );
        conn.query_row(&sql, params![task_id, kind], card).optional().map_err(|_| AppError::Storage)
    }

    /// Marks every open card of the task and kind `cancelled` and returns them, so the caller can clear their buttons.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_card_cancel_open(&self, task_id: &str, kind: &str) -> Result<Vec<CardRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "UPDATE channel_cards SET state = 'cancelled' WHERE task_id = ?1 AND kind = ?2 AND state = 'open'
             RETURNING {COLS}"
        );
        let mut stmt = conn.prepare(&sql).map_err(|_| AppError::Storage)?; // no-mut: query_map needs a mutable statement
        let rows = stmt.query_map(params![task_id, kind], card).map_err(|_| AppError::Storage)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|_| AppError::Storage)
    }
}
