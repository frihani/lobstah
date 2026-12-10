//! The cursor and seen-key part of the channel store port.

use crate::errors::AppError;
use lobstah_core::channel::ids::ChannelName;

/// Storage for the channel cursor and the seen keys. Every call is one statement.
pub trait ChannelState: Send + Sync {
    /// The saved cursor of a channel, or `None` when none is saved.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn cursor(&self, channel: &ChannelName) -> Result<Option<String>, AppError>;

    /// Saves `next` when it is higher as a number than the saved cursor. A lower value changes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn set_cursor(&self, channel: &ChannelName, next: &str) -> Result<(), AppError>;

    /// Records one inbound event key. Returns true when the key is new in the channel.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn seen_insert(&self, channel: &ChannelName, key: &str, now_ms: i64) -> Result<bool, AppError>;

    /// Deletes the keys of every channel seen before `before_ms` and returns how many.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn seen_prune(&self, before_ms: i64) -> Result<usize, AppError>;
}
