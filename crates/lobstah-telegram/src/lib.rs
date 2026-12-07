//! The Telegram Bot API adapter. Slice T1: the token file, the base URL policy and `getMe`.
//!
//! The token has no `Debug` and no `Display`. Only `Token::with_text` reads it, and only this crate can call it.
//! No error text holds a URL, a token or a response body.

mod base;
mod client;
mod envelope;
mod error;
mod token;
mod transport;

pub use base::{API_BASE_ENV, BaseUrl, BaseUrlError, DEFAULT_BASE};
pub use client::{BotClient, BotTransport, Me};
pub use envelope::{Envelope, MAX_BODY_BYTES, MAX_DESCRIPTION_CHARS};
pub use error::TelegramError;
pub use token::{Token, TokenError, load_token};
pub use transport::{CONNECT_TIMEOUT, GET_ME_TIMEOUT, UreqTransport};

#[cfg(test)]
mod tests;
#[cfg(test)]
mod transport_tests;
