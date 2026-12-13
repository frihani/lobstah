//! The `agent:` block (SPEC 21). It sets what the session-start snapshot holds.

use alloc::string::String;

use super::telegram::integer;
use super::{Config, ConfigError, boolean, text};

/// The default cap for `USER.md`, as in the Go build.
pub const DEFAULT_USER_MAX_CHARS: i64 = 4000;

/// The keys of the block, with the Go defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    /// Overrides the workspace folder. `None` means `<config dir>/workspace`.
    pub workspace: Option<String>,
    /// Default true. Off gives no snapshot.
    pub identity: bool,
    /// Default true. Includes `MEMORY.md`.
    pub long_term_memory: bool,
    /// Default 2. Days of `memory/YYYY-MM-DD.md`, today first. Zero means none.
    pub daily_memory_days: i64,
    /// Default true. Kept, nothing reads it yet.
    pub related_work: bool,
    /// Default 20000. The cap for one file.
    pub bootstrap_max_chars: i64,
    /// Default 4000. The cap for `USER.md`.
    pub user_max_chars: i64,
    /// Default 60000. The cap for all files.
    pub bootstrap_total_max_chars: i64,
}

impl Default for Agent {
    fn default() -> Self {
        Self {
            workspace: None,
            identity: true,
            long_term_memory: true,
            daily_memory_days: 2,
            related_work: true,
            bootstrap_max_chars: 20_000,
            user_max_chars: DEFAULT_USER_MAX_CHARS,
            bootstrap_total_max_chars: 60_000,
        }
    }
}

fn limit(key: &'static str, reason: &'static str) -> Result<(), ConfigError> {
    Err(ConfigError { key, line: 0, reason })
}

/// The checks across keys, as in the Go `Validate`. The caps matter only when identity is on.
pub(super) fn validate(a: &Agent) -> Result<(), ConfigError> {
    if a.daily_memory_days < 0 {
        return limit("agent.daily_memory_days", "the value must not be negative");
    }
    if !a.identity {
        return Ok(());
    }
    if a.bootstrap_max_chars < 1 {
        return limit("agent.bootstrap_max_chars", "the value must be at least 1");
    }
    if a.user_max_chars < 1 {
        return limit("agent.user_max_chars", "the value must be at least 1");
    }
    if a.bootstrap_total_max_chars < a.bootstrap_max_chars {
        return limit("agent.bootstrap_total_max_chars", "the value must be at least agent.bootstrap_max_chars");
    }
    Ok(())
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
        "workspace" => ("agent.workspace", 1),
        "identity" => ("agent.identity", 2),
        "long_term_memory" => ("agent.long_term_memory", 4),
        "daily_memory_days" => ("agent.daily_memory_days", 8),
        "related_work" => ("agent.related_work", 16),
        "bootstrap_max_chars" => ("agent.bootstrap_max_chars", 32),
        "user_max_chars" => ("agent.user_max_chars", 64),
        "bootstrap_total_max_chars" => ("agent.bootstrap_total_max_chars", 128),
        _ => return Ok((config, seen)),
    };
    let at = |reason| ConfigError { key: name, line, reason };
    if seen & bit != 0 {
        return Err(at("the key appears twice"));
    }
    let d = Agent::default();
    let a = config.agent.clone();
    let agent = match bit {
        1 => Agent { workspace: text(rest).map_err(at)?, ..a },
        2 => Agent { identity: boolean(rest).map_err(at)?.unwrap_or(d.identity), ..a },
        4 => Agent { long_term_memory: boolean(rest).map_err(at)?.unwrap_or(d.long_term_memory), ..a },
        8 => Agent { daily_memory_days: integer(rest).map_err(at)?.unwrap_or(d.daily_memory_days), ..a },
        16 => Agent { related_work: boolean(rest).map_err(at)?.unwrap_or(d.related_work), ..a },
        32 => Agent { bootstrap_max_chars: integer(rest).map_err(at)?.unwrap_or(d.bootstrap_max_chars), ..a },
        64 => Agent { user_max_chars: integer(rest).map_err(at)?.unwrap_or(d.user_max_chars), ..a },
        _ => {
            Agent { bootstrap_total_max_chars: integer(rest).map_err(at)?.unwrap_or(d.bootstrap_total_max_chars), ..a }
        }
    };
    Ok((Config { agent, ..config }, seen | bit))
}
