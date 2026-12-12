//! The store calls of the run and reopen cards. Any store with card and outbox ports implements `MenuStore`.

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{AppError, CardRow, ChannelCards, ChannelOutbox, Target};

pub trait MenuStore: Send + Sync {
    /// Makes an open card with no message yet. Returns its id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    fn create(&self, task_id: &str, kind: &str, at: &SurfaceRef, payload: &str, now_ms: i64) -> Result<i64, AppError>;
    /// The card of the channel, in any state. A card of another channel is not found.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn find(&self, channel: &ChannelName, id: i64) -> Result<Option<CardRow>, AppError>;
    /// Moves an open card to used, only when the channel, place and message match. A second take returns nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn take(&self, id: i64, at: &MessageRef) -> Result<Option<CardRow>, AppError>;
    /// Cancels every open card of the task and kind in the channel and returns them.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn cancel_open(&self, channel: &ChannelName, task_id: &str, kind: &str) -> Result<Vec<CardRow>, AppError>;
    /// Queues the text of a card with its stored keyboard for a place.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn enqueue_card(
        &self,
        to: &Target,
        text: &Outgoing,
        keyboard: &str,
        card_id: i64,
        now_ms: i64,
    ) -> Result<(), AppError>;
}

impl<T: ChannelCards + ChannelOutbox + Send + Sync> MenuStore for T {
    fn create(&self, task_id: &str, kind: &str, at: &SurfaceRef, payload: &str, now_ms: i64) -> Result<i64, AppError> {
        self.card_create(task_id, kind, at, payload, now_ms)
    }
    fn find(&self, channel: &ChannelName, id: i64) -> Result<Option<CardRow>, AppError> {
        ChannelCards::card(self, channel, id)
    }
    fn take(&self, id: i64, at: &MessageRef) -> Result<Option<CardRow>, AppError> {
        self.card_take(id, at)
    }
    fn cancel_open(&self, channel: &ChannelName, task_id: &str, kind: &str) -> Result<Vec<CardRow>, AppError> {
        self.card_cancel_open(channel, task_id, kind)
    }
    fn enqueue_card(
        &self,
        to: &Target,
        text: &Outgoing,
        keyboard: &str,
        card_id: i64,
        now_ms: i64,
    ) -> Result<(), AppError> {
        self.outbox_enqueue_card(to, text, keyboard, card_id, now_ms)
    }
}
