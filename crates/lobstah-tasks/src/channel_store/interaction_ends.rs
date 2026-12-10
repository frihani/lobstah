//! The end of an interaction in the channel store port: expiry, cancel, the card message and the card end.

use crate::channel_store::interactions::InteractionRow;
use crate::errors::AppError;
use lobstah_core::channel::ids::{ChannelName, MessageId};

/// Storage for the state and the card of an interaction.
pub trait ChannelInteractionEnds: Send + Sync {
    /// Marks every pending interaction of the channel past its expiry `expired`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_expire_due(&self, channel: &ChannelName, now_ms: i64) -> Result<usize, AppError>;

    /// Marks the pending interactions of one task in a channel `cancelled` and returns how many.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_cancel_task(&self, channel: &ChannelName, task_id: &str, now_ms: i64) -> Result<usize, AppError>;

    /// Marks every pending interaction of the channel `cancelled`. The daemon calls it at start.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_cancel_all(&self, channel: &ChannelName, now_ms: i64) -> Result<usize, AppError>;

    /// Stores the id of the message that shows the card. A cleared row stays cleared.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_set_message(&self, id: i64, message: &MessageId) -> Result<(), AppError>;

    /// The interaction id and keyboard of an outbox row of the channel, when the row carries an interaction card.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_row_card(&self, channel: &ChannelName, row_id: i64) -> Result<Option<(i64, String)>, AppError>;

    /// The task, session and creation time (ms) of a pending interaction of the channel. `None` when not pending.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_pending_card(
        &self,
        channel: &ChannelName,
        id: i64,
    ) -> Result<Option<(String, String, i64)>, AppError>;

    /// Moves one pending interaction to `cancelled` for a hand-over to the terminal. Returns whether this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_hand_over(&self, id: i64, now_ms: i64) -> Result<bool, AppError>;

    /// Expires the due pending rows of the channel, then takes the ended cards that still show buttons: at most three,
    /// ended within ten minutes. Each row is returned once.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_take_ended(&self, channel: &ChannelName, now_ms: i64) -> Result<Vec<InteractionRow>, AppError>;
}
