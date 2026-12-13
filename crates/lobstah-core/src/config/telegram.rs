//! The `telegram:` block. Only `enabled`, `poll`, `token_file`, `user_id` and `chat_id` are used today.
//! `ack_text` and the two `*_topics_after` keys are parsed and kept, and nothing reads them yet.

use alloc::string::String;

use super::{Config, ConfigError, Scalar, boolean, scalar, text};

/// The keys of the block. A zero or missing id means not set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Telegram {
    /// Default true, as in the Go build.
    pub enabled: bool,
    /// The poll thread starts only when this is true. Default true. An explicit false turns polling off.
    pub poll: bool,
    /// Permission cards for `PermissionRequest` hooks (SPEC 27). Default true. An explicit false makes the hook decide nothing.
    pub permission_cards: bool,
    pub token_file: Option<String>,
    pub user_id: i64,
    pub chat_id: i64,
    /// Kept, unused.
    pub ack_text: Option<String>,
    /// Kept as written. `close_after_s` reads it (SPEC 28).
    pub close_finished_topics_after: Option<String>,
    /// Kept as written, unused.
    pub purge_finished_topics_after: Option<String>,
}

impl Default for Telegram {
    fn default() -> Self {
        Self {
            enabled: true,
            poll: true,
            permission_cards: true,
            token_file: None,
            user_id: 0,
            chat_id: 0,
            ack_text: None,
            close_finished_topics_after: None,
            purge_finished_topics_after: None,
        }
    }
}

/// The sweep window when `close_finished_topics_after` is absent or unreadable: 240 hours.
pub const CLOSE_AFTER_DEFAULT_S: i64 = 240 * 3_600;

impl Telegram {
    /// The sweep window in seconds. Zero turns the sweep off. An unreadable value gives the default and never fails the load.
    #[must_use]
    pub fn close_after_s(&self) -> i64 {
        self.close_finished_topics_after
            .as_deref()
            .and_then(super::recovery::seconds_text)
            .unwrap_or(CLOSE_AFTER_DEFAULT_S)
    }
}

/// `None` means use the default: a null or a blank value.
pub(super) fn integer(rest: &str) -> Result<Option<i64>, &'static str> {
    const WHOLE: &str = "the value must be a whole number";
    match scalar(rest)? {
        Scalar::Null => Ok(None),
        Scalar::Plain(v) => v.parse::<i64>().map(Some).map_err(|_| WHOLE),
        Scalar::Quoted(_) => Err(WHOLE),
    }
}

/// Stores one key of the block. A duplicate or a wrong value is an error. An unknown key is skipped.
pub(super) fn apply(
    config: Config,
    seen: u16,
    key: &str,
    rest: &str,
    line: usize,
) -> Result<(Config, u16), ConfigError> {
    let (name, bit) = match key {
        "enabled" => ("telegram.enabled", 1),
        "token_file" => ("telegram.token_file", 2),
        "user_id" => ("telegram.user_id", 4),
        "chat_id" => ("telegram.chat_id", 8),
        "ack_text" => ("telegram.ack_text", 16),
        "close_finished_topics_after" => ("telegram.close_finished_topics_after", 32),
        "purge_finished_topics_after" => ("telegram.purge_finished_topics_after", 64),
        "poll" => ("telegram.poll", 128),
        "permission_cards" => ("telegram.permission_cards", 256),
        _ => return Ok((config, seen)),
    };
    let at = |reason| ConfigError { key: name, line, reason };
    if seen & bit != 0 {
        return Err(at("the key appears twice"));
    }
    let t = config.telegram.clone();
    let telegram = match bit {
        1 => Telegram { enabled: boolean(rest).map_err(at)?.unwrap_or(true), ..t },
        2 => Telegram { token_file: text(rest).map_err(at)?, ..t },
        4 => Telegram { user_id: integer(rest).map_err(at)?.unwrap_or(0), ..t },
        8 => Telegram { chat_id: integer(rest).map_err(at)?.unwrap_or(0), ..t },
        16 => Telegram { ack_text: text(rest).map_err(at)?, ..t },
        128 => Telegram { poll: boolean(rest).map_err(at)?.unwrap_or(true), ..t },
        256 => Telegram { permission_cards: boolean(rest).map_err(at)?.unwrap_or(true), ..t },
        32 => Telegram { close_finished_topics_after: text(rest).map_err(at)?, ..t },
        _ => Telegram { purge_finished_topics_after: text(rest).map_err(at)?, ..t },
    };
    Ok((Config { telegram, ..config }, seen | bit))
}
