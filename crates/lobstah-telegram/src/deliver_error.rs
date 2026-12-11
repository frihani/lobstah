//! The map from a Bot API failure class to the neutral delivery error.

use lobstah_delivery::DeliveryError;

use crate::error::TelegramError;
use crate::failure::Class;

/// The short text of a failure. It holds a code or a fixed phrase, never a description, a URL or a token.
fn short(e: &TelegramError) -> String {
    match e {
        TelegramError::Api { code, .. } => format!("Bot API code {code}"),
        other => other.to_string(),
    }
}

/// The delivery error of one Bot API failure, by its class (`failure.rs`).
#[must_use]
pub fn map_error(e: &TelegramError) -> DeliveryError {
    match e.class() {
        Class::Retry { after_secs: Some(s) } => DeliveryError::Retry { after_ms: s.saturating_mul(1000) },
        Class::Retry { after_secs: None } => DeliveryError::Down(short(e)),
        Class::TopicGone => DeliveryError::Gone,
        Class::AlreadyDone => DeliveryError::Unchanged,
        Class::Drop => DeliveryError::Rejected(short(e)),
        Class::Stop => DeliveryError::Auth,
    }
}

/// The result of a call with its error mapped.
pub fn mapped<V>(r: Result<V, TelegramError>) -> Result<V, DeliveryError> {
    r.map_err(|e| map_error(&e))
}

/// A refusal from the adapter itself, before any call.
pub fn refuse<V>(why: &str) -> Result<V, DeliveryError> {
    Err(DeliveryError::Rejected(why.to_owned()))
}
