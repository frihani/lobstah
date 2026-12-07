//! Our own error type. No variant holds a URL, a token or a response body.

use core::fmt;

/// Why a Bot API call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TelegramError {
    Unreachable,
    Timeout,
    Tls,
    /// HTTP 401 or 404 from the Bot API.
    TokenRejected,
    /// `ok: false` with a numeric code. The description is cleaned, capped and free of the token.
    Api {
        code: i64,
        description: String,
        retry_after: Option<u64>,
    },
    BadResponse,
}

impl fmt::Display for TelegramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => f.write_str("Telegram is not reachable"),
            Self::Timeout => f.write_str("Telegram did not answer in time"),
            Self::Tls => f.write_str("the secure connection to Telegram failed"),
            Self::TokenRejected => f.write_str("token rejected by Telegram"),
            Self::Api { code, description, .. } => write!(f, "Telegram error {code}: {description}"),
            Self::BadResponse => f.write_str("Telegram sent a reply that Lobstah cannot read"),
        }
    }
}

impl std::error::Error for TelegramError {}
