//! The store of the send thread: the `ChannelStore` port seen through the traits of the `lobstah-chat` sender loop.

use std::sync::Arc;

use lobstah_chat::sender::{CardSend, OutRow, OutboxStore, StoreFault, SurfaceStore};
use lobstah_core::channel::Phase;
use lobstah_core::task::Lifecycle;
use lobstah_database::SqliteStore;
use lobstah_delivery::MessageRef;
use lobstah_tasks::{ChannelCards, ChannelInteractionEnds, ChannelOutbox, ChannelSurfaces, SurfaceRow};
use lobstah_telegram::ids;

use super::now_ms;
use crate::telegram_rows::{card_of, row_of};

/// The store the send thread reads and writes. The chat id comes from the config.
pub struct Db {
    pub store: Arc<SqliteStore>,
    pub chat_id: i64,
}

impl OutboxStore for Db {
    fn heads_due(&self, now: i64) -> Result<Vec<OutRow>, StoreFault> {
        let rows = self.store.outbox_heads_due(&ids::CHANNEL, now).map_err(|_| StoreFault)?;
        let rows: Result<Vec<_>, i64> = rows.into_iter().map(row_of).collect();
        // A row that cannot convert stays queued. The fault makes the send loop back off.
        let rows = rows.map_err(|id| {
            (crate::daemon::log_sink())(&format!("telegram: outbox row {id} has an id that is not a number"));
            StoreFault
        })?;
        Ok(rows.into_iter().flatten().collect())
    }
    fn next_due(&self) -> Result<Option<i64>, StoreFault> {
        self.store.outbox_next_due(&ids::CHANNEL).map_err(|_| StoreFault)
    }
    fn mark_sent(&self, id: i64) -> Result<(), StoreFault> {
        self.store.outbox_mark_sent(&ids::CHANNEL, id).map_err(|_| StoreFault)
    }
    fn retry_later(&self, id: i64, attempts: u32, next: i64) -> Result<(), StoreFault> {
        self.store.outbox_retry(&ids::CHANNEL, id, attempts, next).map_err(|_| StoreFault)
    }
    fn drop_row(&self, id: i64) -> Result<(), StoreFault> {
        self.store.outbox_drop(&ids::CHANNEL, id).map_err(|_| StoreFault)
    }
    fn drop_group(&self, task: &str, group: i64) -> Result<(), StoreFault> {
        self.store.outbox_drop_group(&ids::CHANNEL, task, group).map(|_| ()).map_err(|_| StoreFault)
    }
    fn set_step(&self, id: i64, step: u32) -> Result<(), StoreFault> {
        self.store.set_outbox_step(&ids::CHANNEL, id, step).map_err(|_| StoreFault)
    }
    fn card_of(&self, row_id: i64) -> Result<Option<CardSend>, StoreFault> {
        let found = if let Some((id, keyboard)) =
            self.store.interaction_row_card(&ids::CHANNEL, row_id).map_err(|_| StoreFault)?
        {
            (-id, keyboard)
        } else if let Some(c) = self.store.outbox_row_card(&ids::CHANNEL, row_id).map_err(|_| StoreFault)? {
            (c.card_id, c.keyboard)
        } else {
            return Ok(None);
        };
        let (card, bad) = card_of(&found.1);
        if card.is_none() {
            let why = if bad > 0 {
                format!("{bad} button(s) that do not parse")
            } else {
                "a keyboard that does not parse".to_owned()
            };
            (crate::daemon::log_sink())(&format!("telegram: row {row_id} has {why}, sent without buttons"));
        }
        Ok(Some(CardSend { card_id: found.0, card }))
    }
    fn card_sent(&self, card_id: i64, message: &MessageRef) -> Result<(), StoreFault> {
        // A negative card id names an interaction card.
        if card_id < 0 {
            return self.store.interaction_set_message(card_id.saturating_neg(), &message.id).map_err(|_| StoreFault);
        }
        self.store.card_set_message(&ids::CHANNEL, card_id, &message.id).map_err(|_| StoreFault)
    }
}

impl SurfaceStore for Db {
    fn surface(&self, task: &str) -> Result<Option<SurfaceRow>, StoreFault> {
        let Some(t) = self.store.surface(&ids::CHANNEL, task).map_err(|_| StoreFault)? else { return Ok(None) };
        // A thread id that is not a number is a store fault, never thread 0. The chat is the configured one.
        let thread_id = ids::thread_id(&t.surface.thread).ok_or(StoreFault)?;
        Ok(Some(SurfaceRow { surface: ids::surface(self.chat_id, thread_id), ..t }))
    }
    fn save_surface(&self, task: &str, row: &SurfaceRow) -> Result<(), StoreFault> {
        self.store.save_surface(task, row, now_ms()).map_err(|_| StoreFault)
    }
    fn set_title(&self, task: &str, title: &str) -> Result<(), StoreFault> {
        self.store.set_surface_title(&ids::CHANNEL, task, title, now_ms()).map_err(|_| StoreFault)
    }
    fn set_closed(&self, task: &str, closed: bool) -> Result<(), StoreFault> {
        self.store.set_surface_closed(&ids::CHANNEL, task, closed, now_ms()).map_err(|_| StoreFault)
    }
    fn set_recreate_ok_at(&self, task: &str, at_ms: i64) -> Result<(), StoreFault> {
        self.store.set_surface_recreate_ok_at(&ids::CHANNEL, task, at_ms, now_ms()).map_err(|_| StoreFault)
    }
    fn task_title(&self, task: &str) -> Result<Option<(String, Phase)>, StoreFault> {
        let found = self.store.task_title(task).map_err(|_| StoreFault)?;
        Ok(found.map(|(title, life)| {
            let phase = match Lifecycle::parse(&life) {
                Some(Lifecycle::Done) => Phase::Done,
                Some(Lifecycle::Archived) => Phase::Archived,
                _ => Phase::Active,
            };
            (title, phase)
        }))
    }
}
