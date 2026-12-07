//! The `ureq` transport. The URL exists only inside `UreqTransport::call`, and every error is mapped there.

use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use ureq::config::Config;
use ureq::tls::{TlsConfig, TlsProvider};

use crate::base::BaseUrl;
use crate::client::BotTransport;
use crate::envelope::{Envelope, MAX_BODY_BYTES};
use crate::error::TelegramError;
use crate::token::Token;

/// How long a connect may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a whole `getMe` call may take.
pub const GET_ME_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a whole `getUpdates` call may take. It is longer than the long poll by 10 seconds.
pub const GET_UPDATES_TIMEOUT: Duration = Duration::from_secs(35);

pub struct UreqTransport {
    token: Token,
    base: BaseUrl,
    agent: ureq::Agent,
    total: Duration,
}

fn agent(total: Duration) -> ureq::Agent {
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    Config::builder()
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_global(Some(total))
        .http_status_as_error(false)
        .max_redirects(0)
        .proxy(None)
        .tls_config(tls)
        .build()
        .into()
}

/// Maps a transport error to ours. The input may hold the URL, so nothing of it is kept.
fn map_error(e: &ureq::Error) -> TelegramError {
    match e {
        ureq::Error::Timeout(_) => TelegramError::Timeout,
        ureq::Error::Io(io) if io.kind() == ErrorKind::TimedOut => TelegramError::Timeout,
        ureq::Error::BodyExceedsLimit(_) => TelegramError::TooLarge,
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => TelegramError::Tls,
        ureq::Error::Io(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => TelegramError::Unreachable,
        _ => TelegramError::BadResponse,
    }
}

/// A read error. A body over the cap is `TooLarge` for a 2xx reply and `BadResponse` for any other status.
fn body_error(e: &ureq::Error, status: u16) -> TelegramError {
    match map_error(e) {
        TelegramError::TooLarge if !(200..300).contains(&status) => TelegramError::BadResponse,
        other => other,
    }
}

impl UreqTransport {
    pub fn new(token: Token, base: BaseUrl, total: Duration) -> Self {
        Self { token, base, agent: agent(total), total }
    }

    fn send(&self, method: &str, body: &Value, timeout: Duration) -> Result<Envelope, TelegramError> {
        let payload = serde_json::to_vec(body).map_err(|_| TelegramError::BadResponse)?;
        self.post(method, "application/json", &payload, timeout)
    }

    fn post(
        &self,
        method: &str,
        content_type: &str,
        payload: &[u8],
        timeout: Duration,
    ) -> Result<Envelope, TelegramError> {
        if method.is_empty() || !method.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(TelegramError::BadResponse);
        }
        let url = self.token.with_text(|t| format!("{}/bot{t}/{method}", self.base.as_str()));
        let mut reply = self // no-mut: body_mut needs &mut
            .agent
            .post(&url)
            .config()
            .timeout_global(Some(timeout.min(self.total)))
            .build()
            .header("Content-Type", content_type)
            .send(payload)
            .map_err(|e| map_error(&e))?;
        let status = reply.status().as_u16();
        let bytes = reply
            .body_mut()
            .with_config()
            .limit(MAX_BODY_BYTES as u64)
            .read_to_vec()
            .map_err(|e| body_error(&e, status))?;
        Envelope::from_body(status, &bytes, &self.token)
    }
}

impl BotTransport for UreqTransport {
    fn call(&self, method: &str, body: &Value, timeout: Duration) -> Result<Envelope, TelegramError> {
        self.send(method, body, timeout)
    }

    fn upload(
        &self,
        method: &str,
        content_type: &str,
        body: &[u8],
        timeout: Duration,
    ) -> Result<Envelope, TelegramError> {
        self.post(method, content_type, body, timeout)
    }
}
