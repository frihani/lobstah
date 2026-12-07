//! The Telegram Bot API adapter. Slices T1 and T2: the token file, the base URL policy, `getMe` and the long poll.
//!
//! The token has no `Debug` and no `Display`. Only `Token::with_text` reads it, and only this crate can call it.
//! No error text holds a URL, a token or a response body.

mod base;
mod cards;
mod chat;
mod client;
mod envelope;
mod error;
mod multipart;
mod outbox;
mod photo;
mod poll;
mod token;
mod topics;
mod transport;
mod update;

pub use base::{API_BASE_ENV, BaseUrl, BaseUrlError, DEFAULT_BASE};
pub use cards::{Button, CardSend, keyboard_json, parse_keyboard};
pub use client::{
    ALLOWED_UPDATES, Batch, BotClient, BotTransport, LONG_POLL_SECS, Me, UPDATES_LIMIT, UPDATES_LIMIT_ONE,
};
pub use envelope::{Envelope, MAX_BODY_BYTES, MAX_DESCRIPTION_CHARS};
pub use error::TelegramError;
pub use outbox::{
    LoopState, MAX_AGE_MS, MAX_ATTEMPTS, OutboxRow, OutboxStore, Rest, RowKind, SendLoop, StoreFault, Topic, TopicStore,
};
pub use poll::{
    Allowed, BACKOFF_CAP, OffsetError, OffsetStore, Pacer, Poller, RETRY_AFTER_CAP, STOP_STEP, SystemPacer,
    UpdateHandler,
};
pub use token::{Token, TokenError, load_token};
pub use topics::{MessageSent, SEND_TIMEOUT, TopicCreated};
pub use transport::{CONNECT_TIMEOUT, GET_ME_TIMEOUT, GET_UPDATES_TIMEOUT, UreqTransport};
pub use update::{CallbackFacts, Incoming, incoming};

#[cfg(test)]
mod outbox_tests;
#[cfg(test)]
mod poll_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transport_tests;
