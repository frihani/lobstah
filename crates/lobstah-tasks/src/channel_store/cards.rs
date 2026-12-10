//! The card part of the channel store port: inline-button cards of a task.

use crate::errors::AppError;
use lobstah_core::channel::ids::{ChannelName, MessageId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};

/// One card. It holds text ids only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardRow {
    /// The local card id.
    pub id: i64,
    /// The task the card belongs to.
    pub task_id: String,
    /// The card kind, such as `run`.
    pub kind: String,
    /// Where the card is shown. It names the channel.
    pub surface: SurfaceRef,
    /// The message that shows the card. Absent until the send is confirmed.
    pub message: Option<MessageId>,
    /// Local data of the card. It is never sent.
    pub payload: String,
    /// `open`, `used` or `cancelled`.
    pub state: String,
    /// Unix ms when the card was made.
    pub created_at: i64,
}

/// Storage for cards. A card is `open` until one tap (`used`) or a replacement (`cancelled`).
pub trait ChannelCards: Send + Sync {
    /// Makes an open card with no message yet and returns its id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    fn card_create(
        &self,
        task_id: &str,
        kind: &str,
        at: &SurfaceRef,
        payload: &str,
        now_ms: i64,
    ) -> Result<i64, AppError>;

    /// Stores the id of the message that shows the card.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn card_set_message(&self, channel: &ChannelName, id: i64, message: &MessageId) -> Result<(), AppError>;

    /// The card of a channel, in any state.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn card(&self, channel: &ChannelName, id: i64) -> Result<Option<CardRow>, AppError>;

    /// Moves an `open` card to `used` and returns it, only when the place and the message match. A second take, or a
    /// take for another message or channel, returns nothing and changes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn card_take(&self, id: i64, at: &MessageRef) -> Result<Option<CardRow>, AppError>;

    /// The newest open card of a task and kind in a channel.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn card_latest_open(&self, channel: &ChannelName, task_id: &str, kind: &str) -> Result<Option<CardRow>, AppError>;

    /// Marks every open card of the task and kind in the channel `cancelled` and returns them.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn card_cancel_open(&self, channel: &ChannelName, task_id: &str, kind: &str) -> Result<Vec<CardRow>, AppError>;
}
