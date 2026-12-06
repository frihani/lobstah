//! Reminder recurrence rules (SPEC 68.4) and the due time forms of `lobstah remind --at` (SPEC 68.5).
//!
//! Every function works on seconds since the epoch and never reads the clock. The rules are in UTC.
//! The workspace has no time zone library and bans `unsafe`, so "local time" is UTC. DESIGN.md says so.

use alloc::format;
use alloc::string::String;

const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;
const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// A parsed rule. `dow` counts from Monday as 0. The original text is kept elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Daily { hour: u32, minute: u32 },
    Weekly { dow: u32, hour: u32, minute: u32 },
    Monthly { day: u32, hour: u32, minute: u32 },
    Hourly { from: u32, to: u32 },
}

/// A whole number: one or more ASCII digits, no sign. Leading zeros pass. Too large a value is `None`.
fn whole(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn clock(text: &str) -> Result<(u32, u32), String> {
    let (h, m) = text.split_once(':').ok_or_else(|| format!("\"{text}\" is not HH:MM"))?;
    let hour = whole(h).filter(|v| *v <= 23).ok_or_else(|| format!("\"{h}\" is not an hour 0-23"))?;
    let minute = whole(m).filter(|v| *v <= 59).ok_or_else(|| format!("\"{m}\" is not a minute 0-59"))?;
    Ok((hour, minute))
}

fn weekday(text: &str) -> Result<u32, String> {
    let lower = text.to_ascii_lowercase();
    let bad = || format!("\"{text}\" is not a weekday (mon/tue/wed/thu/fri/sat/sun)");
    WEEKDAYS.iter().position(|d| *d == lower).and_then(|i| u32::try_from(i).ok()).ok_or_else(bad)
}

fn parse_inner(kind: &str, rest: &str) -> Result<Rule, String> {
    match kind {
        "daily" => clock(rest).map(|(hour, minute)| Rule::Daily { hour, minute }),
        "weekly" => {
            let (d, c) = rest.split_once(':').ok_or("want weekly:DOW:HH:MM")?;
            let dow = weekday(d)?;
            clock(c).map(|(hour, minute)| Rule::Weekly { dow, hour, minute })
        }
        "monthly" => {
            let (d, c) = rest.split_once(':').ok_or("want monthly:DD:HH:MM")?;
            let day = whole(d)
                .filter(|v| (1..=31).contains(v))
                .ok_or_else(|| format!("\"{d}\" is not a day of month 1-31"))?;
            clock(c).map(|(hour, minute)| Rule::Monthly { day, hour, minute })
        }
        _ => hours(rest),
    }
}

fn hours(rest: &str) -> Result<Rule, String> {
    let (a, b) = rest.split_once('-').ok_or_else(|| format!("\"{rest}\" is not H1-H2"))?;
    let hour = |t: &str| whole(t).filter(|v| *v <= 23).ok_or_else(|| format!("\"{t}\" is not an hour 0-23"));
    let (from, to) = (hour(a)?, hour(b)?);
    if from > to {
        return Err(format!("hourly range \"{rest}\" must not wrap past midnight"));
    }
    Ok(Rule::Hourly { from, to })
}

/// Parses a rule.
///
/// # Errors
///
/// Fails with the message of SPEC 68.4. Every message starts with `recur "<rule>": `.
pub fn parse(rule: &str) -> Result<Rule, String> {
    let (kind, rest) = rule.split_once(':').unwrap_or((rule, ""));
    if !["daily", "weekly", "monthly", "hourly"].contains(&kind) {
        return Err(format!("recur \"{rule}\": unknown kind \"{kind}\" (want daily, weekly, monthly, or hourly)"));
    }
    parse_inner(kind, rest).map_err(|why| format!("recur \"{rule}\": {why}"))
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let (y, shifted) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * shifted + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, doy - (153 * mp + 2) / 5 + 1)
}

fn leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 if leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn at(days: i64, hour: u32, minute: u32) -> i64 {
    days * DAY + i64::from(hour) * HOUR + i64::from(minute) * 60
}

/// The smallest instant strictly after `after` that the rule names. One function serves first placement and re-arm.
#[must_use]
pub fn next_after(rule: &Rule, after: i64) -> i64 {
    let today = after.div_euclid(DAY);
    match *rule {
        Rule::Daily { hour, minute } => {
            let t = at(today, hour, minute);
            if t > after { t } else { t + DAY }
        }
        Rule::Weekly { dow, hour, minute } => {
            // 1970-01-01 was a Thursday, which is 3 counting from Monday.
            let first = (0..=7)
                .map(|n| today + n)
                .find(|d| (d + 3).rem_euclid(7) == i64::from(dow) && at(*d, hour, minute) > after);
            first.map_or(after + 7 * DAY, |d| at(d, hour, minute))
        }
        Rule::Monthly { day, hour, minute } => {
            let (y, m, _) = civil_from_days(today);
            let pick = |y: i64, m: i64| at(days_from_civil(y, m, i64::from(day).min(month_days(y, m))), hour, minute);
            let this = pick(y, m);
            if this > after {
                this
            } else if m == 12 {
                pick(y + 1, 1)
            } else {
                pick(y, m + 1)
            }
        }
        Rule::Hourly { from, to } => {
            let next = (after.div_euclid(HOUR) + 1) * HOUR;
            let hour = next.rem_euclid(DAY) / HOUR;
            if hour < i64::from(from) {
                at(next.div_euclid(DAY), from, 0)
            } else if hour > i64::from(to) {
                at(next.div_euclid(DAY) + 1, from, 0)
            } else {
                next
            }
        }
    }
}

/// Reads one number of a due time layout: exactly `width` ASCII digits.
fn digits(text: &str, width: usize) -> Option<i64> {
    if text.len() == width { whole(text).map(i64::from) } else { None }
}

/// Reads `YYYY-MM-DDTHH:MM`, `YYYY-MM-DD HH:MM` or `YYYY-MM-DD`. A bare date means 00:00. Returns seconds since the epoch.
///
/// # Errors
///
/// Fails with a message that names the text when it fits no layout or a number is out of range.
pub fn parse_due(text: &str) -> Result<i64, String> {
    let bad = || format!("--at \"{text}\" is not a date like 2026-12-01 or a time like 2026-12-01T15:04");
    let (date, time) = match text.len() {
        10 => (text, "00:00"),
        16 => (text.get(..10).ok_or_else(bad)?, text.get(11..).ok_or_else(bad)?),
        _ => return Err(bad()),
    };
    if text.len() == 16 && !matches!(text.as_bytes().get(10), Some(b'T' | b' ')) {
        return Err(bad());
    }
    let mut parts = date.split('-'); // no-mut: the iterator advances
    let (y, m, d) = (parts.next(), parts.next(), parts.next());
    let (Some(y), Some(m), Some(d), None) = (y, m, d, parts.next()) else { return Err(bad()) };
    let (y, m, d) = (digits(y, 4).ok_or_else(bad)?, digits(m, 2).ok_or_else(bad)?, digits(d, 2).ok_or_else(bad)?);
    let (h, mi) = time.split_once(':').ok_or_else(bad)?;
    let (h, mi) = (digits(h, 2).ok_or_else(bad)?, digits(mi, 2).ok_or_else(bad)?);
    if !(1..=12).contains(&m) || d < 1 || d > month_days(y, m) || h > 23 || mi > 59 {
        return Err(bad());
    }
    Ok(days_from_civil(y, m, d) * DAY + h * HOUR + mi * 60)
}

/// `YYYY-MM-DD HH:MM` of seconds since the epoch, for the CLI output.
#[must_use]
pub fn minute_text(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(DAY));
    let rest = secs.rem_euclid(DAY);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rest / HOUR, rest % HOUR / 60)
}

#[cfg(test)]
mod tests;
