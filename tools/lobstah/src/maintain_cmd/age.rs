//! Ages and durations for `maintain`: the `--stale-after` parser and the words for an age.

const MINUTE: i64 = 60;
const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

/// The default threshold: 21 days.
pub(super) const DEFAULT_STALE_SECS: i64 = 21 * DAY;

/// `one` for a count of 1, else `many`.
pub(super) fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

/// An age in words: weeks from 14 days, then days, hours, minutes. Under a minute reads `less than a minute`.
pub(super) fn human_age(secs: i64) -> String {
    let (days, hours, minutes) = (secs / DAY, secs / HOUR, secs / MINUTE);
    let count = |n: i64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    if days >= 14 {
        format!("{} weeks", days / 7)
    } else if days >= 1 {
        count(days, "day", "days")
    } else if hours >= 1 {
        count(hours, "hour", "hours")
    } else if minutes >= 1 {
        count(minutes, "minute", "minutes")
    } else {
        "less than a minute".to_owned()
    }
}

/// A duration as Go prints it, to whole milliseconds: `0s`, `250ms`, `1.5s`, `30m0s`, `2h0m0s`.
pub(super) fn go_duration(millis: i64) -> String {
    let (sign, total) = if millis < 0 { ("-", millis.unsigned_abs()) } else { ("", millis.unsigned_abs()) };
    if total == 0 {
        return "0s".to_owned();
    }
    if total < 1000 {
        return format!("{sign}{total}ms");
    }
    let (secs, ms) = (total / 1000, total % 1000);
    let fraction = if ms == 0 { String::new() } else { format!(".{ms:03}").trim_end_matches('0').to_owned() };
    let (hours, minutes, seconds) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (hours, minutes) {
        (0, 0) => format!("{sign}{seconds}{fraction}s"),
        (0, m) => format!("{sign}{m}m{seconds}{fraction}s"),
        (h, m) => format!("{sign}{h}h{m}m{seconds}{fraction}s"),
    }
}

/// Reads a Go duration such as `168h`, `1h30m` or `1.5h` into milliseconds. `None` for any other text.
fn parse_go_duration(text: &str) -> Option<i64> {
    let (negative, body) = match text.as_bytes().first() {
        Some(b'-') => (true, text.get(1..)?),
        Some(b'+') => (false, text.get(1..)?),
        _ => (false, text),
    };
    if body == "0" {
        return Some(0);
    }
    if body.is_empty() {
        return None;
    }
    let total = units(body, 0)?;
    Some(if negative { -total } else { total })
}

/// Milliseconds in one unit, for the units Go accepts and `maintain` needs.
fn unit_millis(unit: &str) -> Option<i64> {
    match unit {
        "ms" => Some(1),
        "s" => Some(1000),
        "m" => Some(60_000),
        "h" => Some(3_600_000),
        _ => None,
    }
}

/// One group, such as `1.5h`, in milliseconds. A fraction is cut to whole milliseconds.
fn group_millis(number: &str, scale: i64) -> Option<i64> {
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let whole: i64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let digits = fraction.get(..fraction.len().min(9))?;
    let numerator: i64 = if digits.is_empty() { 0 } else { digits.parse().ok()? };
    let power = 10_i64.checked_pow(u32::try_from(digits.len()).ok()?)?;
    whole.checked_mul(scale)?.checked_add(numerator.checked_mul(scale)? / power)
}

/// The sum of `<number><unit>` groups, in milliseconds. `acc` is the sum so far.
fn units(rest: &str, acc: i64) -> Option<i64> {
    if rest.is_empty() {
        return Some(acc);
    }
    let digits = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    let (number, after) = rest.split_at(digits);
    let unit_len = after.find(|c: char| c.is_ascii_digit() || c == '.').unwrap_or(after.len());
    let (unit, next) = after.split_at(unit_len);
    let millis = group_millis(number, unit_millis(unit)?)?;
    units(next, acc.checked_add(millis)?)
}

/// Reads `--stale-after`: a whole number of days (at least 1), or a Go duration of at least one hour.
/// The result is in seconds. The errors carry the exact text of the original.
pub(super) fn parse_stale_after(text: &str) -> Result<i64, String> {
    if let Ok(days) = text.parse::<i64>() {
        return match days.checked_mul(DAY) {
            Some(secs) if days >= 1 => Ok(secs),
            _ if days < 1 => Err("maintain: --stale-after must be at least one day".to_owned()),
            _ => Err(not_valid(text)),
        };
    }
    let Some(millis) = parse_go_duration(text) else { return Err(not_valid(text)) };
    if millis < HOUR * 1000 {
        return Err(format!("maintain: --stale-after {} is too short to be useful", go_duration(millis)));
    }
    Ok(millis / 1000)
}

fn not_valid(text: &str) -> String {
    format!("maintain: --stale-after {text:?} is not a number of days or a duration")
}
