//! The base URL policy. A pure function: the caller reads the environment.

use core::fmt;

/// The only base URL a normal run uses.
pub const DEFAULT_BASE: &str = "https://api.telegram.org";
/// The environment variable that may name a loopback base URL for a test.
pub const API_BASE_ENV: &str = "LOBSTAH_TELEGRAM_API_BASE";

/// A base URL that passed the policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseUrl(String);

/// Why a base URL is refused. It never holds the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BaseUrlError;

impl fmt::Display for BaseUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{API_BASE_ENV} must be http:// with 127.0.0.1 or [::1] and a port, or unset")
    }
}

impl std::error::Error for BaseUrlError {}

fn port_ok(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) && text.parse::<u16>().is_ok_and(|p| p != 0)
}

fn loopback(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("http://") else { return false };
    let host_port = rest.strip_suffix('/').unwrap_or(rest);
    let port = host_port.strip_prefix("127.0.0.1:").or_else(|| host_port.strip_prefix("[::1]:"));
    port.is_some_and(port_ok)
}

impl BaseUrl {
    /// `env` is the value of `LOBSTAH_TELEGRAM_API_BASE` in the process's own environment, or `None` when unset.
    ///
    /// # Errors
    ///
    /// Fails for any value that is not `http://` with a loopback IP literal and a port.
    pub fn from_env_value(env: Option<&str>) -> Result<Self, BaseUrlError> {
        match env {
            None => Ok(Self(DEFAULT_BASE.to_owned())),
            Some(v) if loopback(v) => Ok(Self(v.strip_suffix('/').unwrap_or(v).to_owned())),
            Some(_) => Err(BaseUrlError),
        }
    }

    /// True for the production base, false for a loopback override.
    pub fn is_default(&self) -> bool {
        self.0 == DEFAULT_BASE
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}
