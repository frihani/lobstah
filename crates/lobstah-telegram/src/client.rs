//! The client: one trait for the wire, one struct for the calls.

use std::time::Duration;

use lobstah_core::telegram::UpdateFacts;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::envelope::Envelope;
use crate::error::TelegramError;
use crate::transport::{GET_ME_TIMEOUT, GET_UPDATES_TIMEOUT};
use crate::update::{self, Incoming};

/// The long-poll wait, in seconds, that `getUpdates` carries.
pub const LONG_POLL_SECS: u64 = 25;
/// The most updates one `getUpdates` call asks for.
///
/// Size estimate for one update, as Telegram sends it with non-ASCII escaped: a 4096 unit text is up to
/// 24 KiB, its nested reply another 24 KiB, and up to 100 entities per message with a 2 KiB link each add
/// up to 220 KiB for the message and the same for the reply. That is about 0.5 MiB, under the 1 MiB cap.
/// Ten of them can reach about 5 MiB, so a batch can pass the cap. The poll loop then retries with
/// limit 1, and a single update always fits. The cap stays at 1 MiB.
pub const UPDATES_LIMIT: u32 = 10;
/// The limit of the retry after a reply over the cap.
pub const UPDATES_LIMIT_ONE: u32 = 1;
/// The only update kinds the bot asks for.
pub const ALLOWED_UPDATES: [&str; 2] = ["message", "callback_query"];

/// One Bot API call: a method name, a JSON body and a total timeout in, a parsed envelope out. Tests fake it.
pub trait BotTransport {
    /// # Errors
    ///
    /// Fails with our own error type. It never holds a URL, a token or a body.
    fn call(&self, method: &str, body: &Value, timeout: Duration) -> Result<Envelope, TelegramError>;

    /// One call with a ready-made body and its content type, for a file upload. The default refuses.
    ///
    /// # Errors
    ///
    /// Same as `call`.
    fn upload(
        &self,
        _method: &str,
        _content_type: &str,
        _body: &[u8],
        _timeout: Duration,
    ) -> Result<Envelope, TelegramError> {
        Err(TelegramError::BadResponse)
    }
}

/// The reply of `getMe`. Unknown fields are ignored.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Me {
    pub id: i64,
    pub username: Option<String>,
    /// Whether private chats may have topics. Missing means false.
    #[serde(default)]
    pub has_topics_enabled: bool,
}

/// The updates of one poll and the count of items that had no integer `update_id`.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub updates: Vec<UpdateFacts>,
    /// One entry per update, in the same order.
    pub incoming: Vec<Incoming>,
    pub skipped: usize,
}

pub struct BotClient<T> {
    transport: T,
}

/// A shared transport: the poll thread and the send thread hold one `Arc`, so the token is loaded once.
impl<T: BotTransport + ?Sized> BotTransport for std::sync::Arc<T> {
    fn call(&self, method: &str, body: &Value, timeout: Duration) -> Result<Envelope, TelegramError> {
        (**self).call(method, body, timeout)
    }

    fn upload(
        &self,
        method: &str,
        content_type: &str,
        body: &[u8],
        timeout: Duration,
    ) -> Result<Envelope, TelegramError> {
        (**self).upload(method, content_type, body, timeout)
    }
}

/// The `result` of an `ok: true` reply, or the mapped error.
pub(crate) fn result_of(env: Envelope) -> Result<Value, TelegramError> {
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
    env.result.ok_or(TelegramError::BadResponse)
}

impl<T: BotTransport> BotClient<T> {
    pub const fn new(transport: T) -> Self {
        Self { transport }
    }

    pub(crate) const fn transport(&self) -> &T {
        &self.transport
    }

    /// Asks Telegram who the token belongs to.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport error, `TokenRejected` for code 401 or 404, `Api` for any other
    /// `ok: false`, and `BadResponse` when the result is missing or has the wrong shape.
    pub fn get_me(&self) -> Result<Me, TelegramError> {
        let result = result_of(self.transport.call("getMe", &json!({}), GET_ME_TIMEOUT)?)?;
        serde_json::from_value(result).map_err(|_| TelegramError::BadResponse)
    }

    /// One long poll of at most `limit` updates. Returns the facts of each update, in order, and the count of
    /// items skipped because they have no integer `update_id`.
    ///
    /// # Errors
    ///
    /// Same as `get_me`, `TooLarge` when the reply is over the cap, and `BadResponse` when the result is not a list.
    pub fn get_updates(&self, offset: i64, timeout_secs: u64, limit: u32) -> Result<Batch, TelegramError> {
        let body =
            json!({"offset": offset, "timeout": timeout_secs, "limit": limit, "allowed_updates": ALLOWED_UPDATES});
        let result = result_of(self.transport.call("getUpdates", &body, GET_UPDATES_TIMEOUT)?)?;
        let Value::Array(items) = result else { return Err(TelegramError::BadResponse) };
        let incoming: Vec<Incoming> = items.iter().filter_map(update::incoming).collect();
        let updates: Vec<UpdateFacts> = incoming.iter().map(|i| i.facts).collect();
        let skipped = items.len().saturating_sub(updates.len());
        Ok(Batch { updates, incoming, skipped })
    }
}
