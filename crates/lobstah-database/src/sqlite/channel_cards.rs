//! The `channel_cards` table: inline-button cards (TELEGRAM_PLAN slice T6).
//!
//! A card is `open` until one tap (`used`) or a replacement (`cancelled`). `take` is one atomic update.
//! `payload` is local only and never sent. The outbox row of a card holds the keyboard.

use super::SqliteStore;
use super::channel_cols as cols;
use lobstah_core::channel::ids::{ChannelName, MessageId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{AppError, CardRow, ChannelCards};
use rusqlite::{OptionalExtension, params};

const COLS: &str = "id, task_id, kind, area_ref, thread_ref, message_ref, payload, state, created_at";

fn storage<T>(r: rusqlite::Result<T>) -> Result<T, AppError> {
    r.map_err(|_| AppError::Storage)
}

fn card<'a>(channel: &'a ChannelName) -> impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<CardRow> + 'a {
    move |r| {
        Ok(CardRow {
            id: r.get(0)?,
            task_id: r.get(1)?,
            kind: r.get(2)?,
            surface: cols::surface(r, channel, 3)?,
            message: cols::message_opt(r, 5)?,
            payload: r.get(6)?,
            state: r.get(7)?,
            created_at: r.get(8)?,
        })
    }
}

impl ChannelCards for SqliteStore {
    fn card_create(
        &self,
        task_id: &str,
        kind: &str,
        at: &SurfaceRef,
        payload: &str,
        now_ms: i64,
    ) -> Result<i64, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_cards (task_id, kind, channel, area_ref, thread_ref, payload, created_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        let args = params![task_id, kind, at.channel.as_str(), at.area.as_str(), at.thread.as_str(), payload, now_ms];
        storage(conn.execute(sql, args))?;
        Ok(conn.last_insert_rowid())
    }

    fn card_set_message(&self, channel: &ChannelName, id: i64, message: &MessageId) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_cards SET message_ref = ?2 WHERE id = ?1 AND channel = ?3";
        storage(conn.execute(sql, params![id, message.as_str(), channel.as_str()])).map(|_| ())
    }

    fn card(&self, channel: &ChannelName, id: i64) -> Result<Option<CardRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!("SELECT {COLS} FROM channel_cards WHERE id = ?1 AND channel = ?2");
        storage(conn.query_row(&sql, params![id, channel.as_str()], card(channel)).optional())
    }

    fn card_take(&self, id: i64, at: &MessageRef) -> Result<Option<CardRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "UPDATE channel_cards SET state = 'used'
             WHERE id = ?1 AND channel = ?2 AND state = 'open' AND area_ref = ?3 AND thread_ref = ?4 AND message_ref = ?5
             RETURNING {COLS}"
        );
        let s = &at.surface;
        let args = params![id, s.channel.as_str(), s.area.as_str(), s.thread.as_str(), at.id.as_str()];
        storage(conn.query_row(&sql, args, card(&s.channel)).optional())
    }

    fn card_latest_open(&self, channel: &ChannelName, task_id: &str, kind: &str) -> Result<Option<CardRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "SELECT {COLS} FROM channel_cards WHERE task_id = ?1 AND kind = ?2 AND channel = ?3 AND state = 'open'
             ORDER BY id DESC LIMIT 1"
        );
        storage(conn.query_row(&sql, params![task_id, kind, channel.as_str()], card(channel)).optional())
    }

    fn card_cancel_open(&self, channel: &ChannelName, task_id: &str, kind: &str) -> Result<Vec<CardRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "UPDATE channel_cards SET state = 'cancelled'
             WHERE task_id = ?1 AND kind = ?2 AND channel = ?3 AND state = 'open' RETURNING {COLS}"
        );
        let mut stmt = storage(conn.prepare(&sql))?; // no-mut: query_map needs a mutable statement
        let rows = storage(stmt.query_map(params![task_id, kind, channel.as_str()], card(channel)))?;
        storage(rows.collect())
    }
}
