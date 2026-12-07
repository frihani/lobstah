//! The `recovery:` block. Only `terminal_presence` is read today (SPEC 26).

use super::{Config, ConfigError, Scalar, scalar};

/// The keys of the block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recovery {
    /// The presence window in seconds. `None` means the default of 5 minutes. Zero turns presence routing off.
    pub terminal_presence_s: Option<i64>,
}

/// The presence window when the key is absent: 5 minutes.
pub const TERMINAL_PRESENCE_DEFAULT_S: i64 = 300;

const NS_PER_S: u128 = 1_000_000_000;

fn ns_per(unit: &str) -> Option<u128> {
    match unit {
        "ns" => Some(1),
        "us" | "µs" | "μs" => Some(1_000),
        "ms" => Some(1_000_000),
        "s" => Some(NS_PER_S),
        "m" => Some(60 * NS_PER_S),
        "h" => Some(3_600 * NS_PER_S),
        _ => None,
    }
}

/// One run of a decimal number with an optional fraction and a unit. Returns the nanoseconds and the text after it.
/// `bare` lets a run with no unit count as seconds.
fn run(s: &str, bare: bool) -> Option<(u128, &str)> {
    let digits_end = |t: &str| t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let (int, after) = s.split_at(digits_end(s));
    let (frac, after) = match after.strip_prefix('.') {
        Some(t) => t.split_at(digits_end(t)),
        None => ("", after),
    };
    if int.is_empty() && frac.is_empty() {
        return None;
    }
    let (unit, rest) = after.split_at(after.find(|c: char| c.is_ascii_digit() || c == '.').unwrap_or(after.len()));
    let per = if bare && unit.is_empty() { NS_PER_S } else { ns_per(unit)? };
    let whole = if int.is_empty() { 0 } else { int.parse::<u128>().ok()? };
    let kept = frac.get(..frac.len().min(18)).unwrap_or("");
    let fraction = if kept.is_empty() { 0 } else { kept.parse::<u128>().ok()? };
    let scale = 10u128.checked_pow(u32::try_from(kept.len()).ok()?)?;
    let ns = whole.checked_mul(per)?.checked_add(fraction.checked_mul(per)? / scale)?;
    Some((ns, rest))
}

/// The total nanoseconds of a Go duration string or a bare number of seconds.
fn nanos(v: &str) -> Option<u128> {
    let bare = !v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.');
    let mut rest = v.strip_prefix('+').unwrap_or(v); // no-mut: the loop consumes it
    let mut total = 0u128; // no-mut: the loop sums into it
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let (ns, after) = run(rest, bare)?;
        total = total.checked_add(ns)?;
        rest = after;
    }
    Some(total)
}

/// The window in whole seconds, rounded down, from a quoted or plain Go duration or a number of seconds.
/// A positive value that rounds down to 0 gives 1, so only an explicit zero turns presence off.
/// `None` for a null, a negative value, junk or an overflow: the base ignored this section, so a bad value
/// here must never turn Telegram off.
fn seconds(rest: &str) -> Option<i64> {
    let (Scalar::Plain(v) | Scalar::Quoted(v)) = scalar(rest).ok()? else {
        return None;
    };
    seconds_text(&v)
}

/// The same rule for a value that is already unquoted. `telegram.close_finished_topics_after` reuses it.
pub(super) fn seconds_text(v: &str) -> Option<i64> {
    let total = nanos(v.trim())?;
    let secs = total / NS_PER_S;
    i64::try_from(if total > 0 && secs == 0 { 1 } else { secs }).ok()
}

/// Stores one key of the block. A duplicate is an error, as in the other known sections. An unknown key is skipped.
pub(super) fn apply(config: Config, seen: u8, key: &str, rest: &str, line: usize) -> Result<(Config, u8), ConfigError> {
    if key != "terminal_presence" {
        return Ok((config, seen));
    }
    if seen != 0 {
        return Err(ConfigError { key: "recovery.terminal_presence", line, reason: "the key appears twice" });
    }
    Ok((Config { recovery: Recovery { terminal_presence_s: seconds(rest) }, ..config }, 1))
}

#[cfg(test)]
mod tests {
    use crate::config::parse;
    use alloc::format;

    fn window(text: &str) -> Option<i64> {
        parse(text).map(|c| c.recovery.terminal_presence_s).unwrap_or(Some(-1))
    }

    fn value(v: &str) -> Option<i64> {
        window(&format!("recovery:\n  terminal_presence: {v}\n"))
    }

    #[test]
    fn the_window_reads_durations_and_seconds() {
        let table = [
            ("5m", Some(300)),
            ("\"5m\"", Some(300)),
            ("'5m'", Some(300)),
            ("90s # x", Some(90)),
            ("2m30s", Some(150)),
            ("1h30m", Some(5400)),
            ("500ms", Some(1)),
            ("1ms", Some(1)),
            ("1.5m", Some(90)),
            ("2.5", Some(2)),
            ("300", Some(300)),
            ("0", Some(0)),
            ("0s", Some(0)),
            ("0ms", Some(0)),
            ("\"0\"", Some(0)),
            ("1500ms", Some(1)),
            ("1.5h", Some(5400)),
            ("100us", Some(1)),
            ("100µs", Some(1)),
            ("+5m", Some(300)),
            ("null", None),
            ("~", None),
            ("", None),
            ("soon", None),
            ("-5m", None),
            ("-1", None),
            ("5x", None),
            ("5", Some(5)),
            ("5m3", None),
            ("m", None),
            (".", None),
            ("1h-5m", None),
            ("{a: 1}", None),
            ("99999999999999999999h", None),
            ("99999999999999999999999999999999999999999999", None),
            ("1.99999999999999999999999999999s", Some(1)),
        ];
        for (v, want) in table {
            assert_eq!(value(v), want, "value {v:?}");
        }
    }

    #[test]
    fn an_absent_key_gives_the_default() {
        assert_eq!(window(""), None);
        assert_eq!(window("recovery:\n  interaction_timeout: 8h\n"), None);
    }

    #[test]
    fn an_unreadable_window_never_fails_the_config() {
        for v in ["soon", "-5m", "5x", "99999999999999999999h"] {
            let text = format!("recovery:\n  terminal_presence: {v}\ntelegram:\n  user_id: 7\n");
            let config = parse(&text).expect("the config loads");
            assert_eq!(config.recovery.terminal_presence_s, None, "value {v:?}");
            assert_eq!(config.telegram.user_id, 7, "value {v:?}");
        }
    }

    #[test]
    fn a_repeated_window_key_is_still_an_error() {
        let err = parse("recovery:\n  terminal_presence: 1\n  terminal_presence: 2\n").expect_err("a duplicate");
        assert_eq!((err.key, err.line), ("recovery.terminal_presence", 3));
    }

    #[test]
    fn an_inline_recovery_value_is_ignored_and_the_rest_loads() {
        for head in
            ["recovery: {}", "recovery: {terminal_presence: 5m}", "recovery: null", "recovery: ~", "recovery: 5m"]
        {
            let config = parse(&format!("{head}\ntelegram:\n  user_id: 7\n")).expect("the config loads");
            assert_eq!(config.recovery.terminal_presence_s, None, "head {head:?}");
            assert_eq!(config.telegram.user_id, 7, "head {head:?}");
        }
    }

    #[test]
    fn the_spec_keys_load_with_the_window() {
        let text = "recovery:\n  native_resume_timeout: 45\n  interaction_timeout: 8h\n  terminal_presence: 2m\n  \
                    tool_summary_max_bytes: 400\n  checkpoint_message_max_bytes: 3000\ntelegram:\n  chat_id: 9\n";
        let config = parse(text).expect("the config loads");
        assert_eq!(config.recovery.terminal_presence_s, Some(120));
        assert_eq!(config.telegram.chat_id, 9);
    }

    #[test]
    fn a_repeated_recovery_map_is_an_error() {
        let err = parse("recovery:\n  terminal_presence: 1\nrecovery:\n").expect_err("a repeated section");
        assert_eq!((err.key, err.line), ("recovery", 3));
    }
}
