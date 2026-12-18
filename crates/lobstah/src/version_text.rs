//! The four-line `--version` text. `build.rs` supplies the build values.

/// Format Unix seconds as a UTC `YYYY-MM-DD` date.
#[must_use]
pub fn utc_date(secs: u64) -> String {
    let z = secs / 86_400 + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The four lines. A blank or bad epoch gives `unknown` as the date.
#[must_use]
pub fn render(version: &str, commit: &str, epoch: &str, rust: &str) -> String {
    let built = epoch.parse::<u64>().map_or_else(|_| "unknown".to_owned(), utc_date);
    format!("lobstah {version}\n  commit: {commit}\n  built:  {built}\n  rust:   {rust}")
}

/// The text of this build.
#[must_use]
pub fn text() -> String {
    render(
        env!("CARGO_PKG_VERSION"),
        env!("LOBSTAH_BUILD_COMMIT"),
        env!("LOBSTAH_BUILD_EPOCH"),
        env!("LOBSTAH_BUILD_RUST"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_utc_civil_days() {
        assert_eq!(utc_date(0), "1970-01-01");
        assert_eq!(utc_date(951_782_400), "2000-02-29");
        assert_eq!(utc_date(1_709_164_799), "2024-02-28");
        assert_eq!(utc_date(1_709_164_800), "2024-02-29");
        assert_eq!(utc_date(1_765_670_400), "2025-12-14");
        assert_eq!(utc_date(1_798_070_399), "2026-12-23");
    }

    #[test]
    fn render_has_four_lines_and_a_bad_epoch_is_unknown() {
        let t = render("1.2.3", "abc1234", "0", "1.90.0 linux/x86_64");
        assert_eq!(t, "lobstah 1.2.3\n  commit: abc1234\n  built:  1970-01-01\n  rust:   1.90.0 linux/x86_64");
        assert!(render("1", "c", "", "r").contains("built:  unknown"));
    }
}
