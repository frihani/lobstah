//! Go timestamps (RFC 3339, trimmed nanoseconds) to the Rust seconds form.

const SECS_PER_DAY: i64 = 86_400;

fn digits(text: &str, from: usize, to: usize) -> Option<i64> {
    let part = text.get(from..to)?;
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

fn format(secs: i64) -> String {
    let (y, m, d) = civil_from_days(secs.div_euclid(SECS_PER_DAY));
    let rest = secs.rem_euclid(SECS_PER_DAY);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// The offset in seconds of the zone suffix, when the suffix is `Z` or `+HH:MM` or `-HH:MM`.
fn offset(zone: &str) -> Option<i64> {
    if zone == "Z" {
        return Some(0);
    }
    let sign = match zone.get(..1)? {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    if zone.len() != 6 || zone.get(3..4) != Some(":") {
        return None;
    }
    let (h, m) = (digits(zone, 1, 3)?, digits(zone, 4, 6)?);
    (h < 24 && m < 60).then_some(sign * (h * 3600 + m * 60))
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fraction](Z|+HH:MM|-HH:MM)` and writes whole seconds in UTC. `None` when it does not parse.
pub fn normalize(text: &str) -> Option<String> {
    unix_secs(text).map(format)
}

/// The same text as Unix milliseconds, with the fraction dropped. `None` when it does not parse.
pub fn unix_ms(text: &str) -> Option<i64> {
    unix_secs(text)?.checked_mul(1000)
}

fn unix_secs(text: &str) -> Option<i64> {
    let (year, month, day) = (digits(text, 0, 4)?, digits(text, 5, 7)?, digits(text, 8, 10)?);
    let (hour, minute, second) = (digits(text, 11, 13)?, digits(text, 14, 16)?, digits(text, 17, 19)?);
    let seps = [(4, "-"), (7, "-"), (10, "T"), (13, ":"), (16, ":")];
    if seps.iter().any(|(at, s)| text.get(*at..*at + 1) != Some(*s)) {
        return None;
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let rest = text.get(19..)?;
    let zone = match rest.strip_prefix('.') {
        Some(frac) => {
            let n = frac.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 { return None } else { frac.get(n..)? }
        }
        None => rest,
    };
    let secs = days_from_civil(year, month, day) * SECS_PER_DAY + hour * 3600 + minute * 60 + second;
    Some(secs - offset(zone)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimmed_nanoseconds_become_seconds() {
        assert_eq!(normalize("2026-12-03T10:20:30.5Z").as_deref(), Some("2026-12-03T10:20:30Z"));
        assert_eq!(normalize("2026-12-03T10:20:30.123456789Z").as_deref(), Some("2026-12-03T10:20:30Z"));
        assert_eq!(normalize("2026-12-03T10:20:30Z").as_deref(), Some("2026-12-03T10:20:30Z"));
    }

    #[test]
    fn offsets_convert_to_utc() {
        assert_eq!(normalize("2026-01-01T00:30:00+01:00").as_deref(), Some("2025-12-31T23:30:00Z"));
        assert_eq!(normalize("2024-02-29T23:00:00-02:00").as_deref(), Some("2024-03-01T01:00:00Z"));
    }

    #[test]
    fn trimmed_times_sort_after_normalizing() {
        let a = normalize("2026-12-03T10:20:30.9Z").unwrap();
        let b = normalize("2026-12-03T10:20:31.123Z").unwrap();
        assert!(a < b);
    }

    #[test]
    fn unix_ms_drops_the_fraction() {
        assert_eq!(unix_ms("1970-01-01T00:00:01.9Z"), Some(1000));
        assert_eq!(unix_ms("2026-12-03T10:20:30Z"), Some(1_796_293_230_000));
        assert_eq!(unix_ms("nope"), None);
    }

    #[test]
    fn bad_text_is_none() {
        for bad in [
            "",
            "yesterday",
            "2026-13-03T10:20:30Z",
            "2026-12-03 10:20:30Z",
            "2026-12-03T10:20:30",
            "2026-12-03T10:20:30.Z",
            "2026-12-03T25:00:00Z",
        ] {
            assert_eq!(normalize(bad), None, "{bad}");
        }
    }
}
