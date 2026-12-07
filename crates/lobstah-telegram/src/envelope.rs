//! The Bot API reply: parsed into typed structs, with unknown fields ignored.

use serde::Deserialize;
use serde_json::Value;

use crate::error::TelegramError;
use crate::token::Token;

/// The largest reply body this crate reads.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
/// The longest description kept from an error reply.
pub const MAX_DESCRIPTION_CHARS: usize = 200;

#[derive(Deserialize)]
struct Params {
    retry_after: Option<u64>,
}

#[derive(Deserialize)]
struct Raw {
    ok: bool,
    result: Option<Value>,
    error_code: Option<i64>,
    description: Option<String>,
    parameters: Option<Params>,
}

/// One parsed reply. `description` is already cleaned and capped.
#[derive(Clone, Debug, PartialEq)]
pub struct Envelope {
    pub ok: bool,
    pub result: Option<Value>,
    pub error_code: Option<i64>,
    pub description: Option<String>,
    pub retry_after: Option<u64>,
}

/// Control characters become spaces, the text is cut to the cap, and a text with the token is withheld.
fn clean(raw: &str, token: &Token) -> String {
    let leaks = |t: &str| token.with_text(|secret| t.contains(secret));
    if leaks(raw) {
        return "[withheld]".to_owned();
    }
    let spaced: String = raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let cut: String = spaced.trim().chars().take(MAX_DESCRIPTION_CHARS).collect();
    if leaks(&cut) { "[withheld]".to_owned() } else { cut }
}

impl Envelope {
    /// Maps the HTTP status and the body. A 401 or a 404 is a rejected token, whatever the body says.
    ///
    /// # Errors
    ///
    /// Fails with `TokenRejected` for 401 and 404, `TooLarge` for a 2xx body over the cap, `BadResponse` for a non-2xx body over the cap, and `BadResponse` for a body
    /// that is not the expected JSON, or an `ok: true` reply with a failing status.
    pub fn from_body(status: u16, body: &[u8], token: &Token) -> Result<Self, TelegramError> {
        if matches!(status, 401 | 404) {
            return Err(TelegramError::TokenRejected);
        }
        if body.len() > MAX_BODY_BYTES {
            return Err(if (200..300).contains(&status) {
                TelegramError::TooLarge
            } else {
                TelegramError::BadResponse
            });
        }
        let raw: Raw = serde_json::from_slice(body).map_err(|_| TelegramError::BadResponse)?;
        if raw.ok && !(200..300).contains(&status) {
            return Err(TelegramError::BadResponse);
        }
        Ok(Self {
            ok: raw.ok,
            result: raw.result,
            error_code: raw.error_code,
            description: raw.description.map(|d| clean(&d, token)),
            retry_after: raw.parameters.and_then(|p| p.retry_after),
        })
    }
}
