//! UTC timestamps in RFC 3339 form, with no time crate.

use std::time::{SystemTime, UNIX_EPOCH};

const SECS_PER_DAY: i64 = 86_400;

/// Formats `secs` since the Unix epoch as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(SECS_PER_DAY);
    let rest = secs.rem_euclid(SECS_PER_DAY);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (rest / 3600, rest % 3600 / 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// The current time in RFC 3339 form. A clock before 1970 gives the epoch.
pub fn now_rfc3339() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    rfc3339(secs)
}

/// Seconds since the Unix epoch of a `YYYY-MM-DDTHH:MM:SS` text. Fraction and zone are ignored. `None` for other text.
pub fn epoch_secs(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (y, era_month) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * era_month + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * SECS_PER_DAY + num(11, 13)? * 3600 + num(14, 16)? * 60 + num(17, 19)?)
}

/// Days since 1970-01-01 to (year, month, day), by Howard Hinnant's civil algorithm.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_instants() {
        let cases = [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (1_709_210_096, "2024-02-29T12:34:56Z"),
            (4_102_444_800, "2100-01-01T00:00:00Z"),
            (1_709_164_799, "2024-02-28T23:59:59Z"),
            (-1, "1969-12-31T23:59:59Z"),
        ];
        for (secs, expected) in cases {
            assert_eq!(rfc3339(secs), expected, "secs {secs}");
        }
    }

    #[test]
    fn epoch_secs_reads_what_rfc3339_writes() {
        for secs in [0, 86_399, 951_782_400, 1_767_225_600, 1_782_000_123] {
            assert_eq!(epoch_secs(&rfc3339(secs)), Some(secs));
        }
        assert_eq!(epoch_secs("2026-01-01T00:00:00.123456+02:00"), epoch_secs("2026-01-01T00:00:00Z"));
        assert_eq!(epoch_secs("yesterday"), None);
        assert_eq!(epoch_secs("2026-01-01 00:00:00"), None);
    }

    #[test]
    fn now_has_the_rfc3339_shape() {
        let text = now_rfc3339();
        assert_eq!(text.len(), 20);
        assert!(text.ends_with('Z') && text.as_bytes().get(10) == Some(&b'T'));
        assert!(text.as_str() > "2024-01-01T00:00:00Z");
    }
}
