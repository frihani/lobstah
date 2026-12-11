//! The inbound side of a channel.

use crate::error::DeliveryError;
use crate::types::Batch;

/// Receives events. One thread per channel is the only caller.
pub trait Inbound: Send {
    /// Blocks up to `wait_s` seconds and returns the events after `cursor`.
    /// The adapter keeps the facts the caller needs to admit or drop a sender. It does not decide.
    /// Content the flows never use is left out of the batch. The cursor still moves past it.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn poll(&mut self, cursor: Option<&str>, wait_s: u32) -> Result<Batch, DeliveryError>;
}
