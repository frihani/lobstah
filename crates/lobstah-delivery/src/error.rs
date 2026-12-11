//! The error every channel call returns.

use std::error::Error;
use std::fmt;

/// Why a channel call failed. The text never holds a URL, a token or a response body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryError {
    /// The platform asks the caller to wait. Try again after this many milliseconds.
    Retry {
        /// How long to wait before the next try.
        after_ms: u64,
    },
    /// The surface or message no longer exists.
    Gone,
    /// The state asked for is already in place. The caller counts the call as done.
    Unchanged,
    /// The platform refused our credentials. The caller stops the channel.
    Auth,
    /// The platform refused the call. A retry will not help.
    Rejected(String),
    /// The platform could not be reached. A retry may help.
    Down(String),
}

impl fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Retry { after_ms } => write!(f, "retry after {after_ms} ms"),
            Self::Gone => f.write_str("the surface or message is gone"),
            Self::Unchanged => f.write_str("the state is already in place"),
            Self::Auth => f.write_str("the channel credentials are refused"),
            Self::Rejected(why) => write!(f, "rejected: {why}"),
            Self::Down(why) => write!(f, "channel down: {why}"),
        }
    }
}

impl Error for DeliveryError {}
