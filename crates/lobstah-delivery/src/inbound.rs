//! The inbound side of a channel.

use crate::error::DeliveryError;
use crate::types::Batch;

/// Receives events. One thread per channel is the only caller.
pub trait Inbound: Send {
    /// Blocks up to `wait_s` seconds and returns the events after `cursor`.
    /// The adapter drops events from users it does not admit. The caller checks again.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn poll(&mut self, cursor: Option<&str>, wait_s: u32) -> Result<Batch, DeliveryError>;
}
