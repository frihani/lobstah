//! The client: one trait for the wire, one struct for the calls.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::envelope::Envelope;
use crate::error::TelegramError;

/// One Bot API call: a method name and a JSON body in, a parsed envelope out. Tests fake it.
pub trait BotTransport {
    /// # Errors
    ///
    /// Fails with our own error type. It never holds a URL, a token or a body.
    fn call(&self, method: &str, body: &Value) -> Result<Envelope, TelegramError>;
}

/// The reply of `getMe`. Unknown fields are ignored.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Me {
    pub id: i64,
    pub username: Option<String>,
}

pub struct BotClient<T> {
    transport: T,
}

impl<T: BotTransport> BotClient<T> {
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Asks Telegram who the token belongs to.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport error, `TokenRejected` for code 401 or 404, `Api` for any other
    /// `ok: false`, and `BadResponse` when the result is missing or has the wrong shape.
    pub fn get_me(&self) -> Result<Me, TelegramError> {
        let env = self.transport.call("getMe", &json!({}))?;
        if !env.ok {
            return Err(match env.error_code {
                Some(401 | 404) => TelegramError::TokenRejected,
                code => TelegramError::Api {
                    code: code.unwrap_or(0),
                    description: env.description.unwrap_or_default(),
                    retry_after: env.retry_after,
                },
            });
        }
        let result = env.result.ok_or(TelegramError::BadResponse)?;
        serde_json::from_value(result).map_err(|_| TelegramError::BadResponse)
    }
}
