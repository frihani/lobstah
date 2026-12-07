//! Presence routing (SPEC 26): whether someone is at the terminal of a task. A pure rule on plain numbers.

/// True when a terminal had input within `window_s` seconds of `now_s`.
///
/// A zero or negative window turns the rule off. No client means nobody is there.
/// An activity time in the future counts as present. Overflow counts as not present.
#[must_use]
pub fn present(now_s: i64, newest_client_activity_s: Option<i64>, window_s: i64) -> bool {
    if window_s <= 0 {
        return false;
    }
    let Some(activity) = newest_client_activity_s else { return false };
    if activity > now_s {
        return true;
    }
    now_s.checked_sub(activity).is_some_and(|age| age <= window_s)
}

#[cfg(test)]
mod tests {
    use super::present;

    #[test]
    fn the_rule_follows_the_table() {
        let cases = [
            ("no client", present(1000, None, 300), false),
            ("inside", present(1000, Some(900), 300), true),
            ("exactly at the boundary", present(1000, Some(700), 300), true),
            ("one second outside", present(1000, Some(699), 300), false),
            ("window zero", present(1000, Some(1000), 0), false),
            ("window negative", present(1000, Some(1000), -5), false),
            ("future activity", present(1000, Some(5000), 300), true),
            ("same second", present(1000, Some(1000), 1), true),
        ];
        for (name, got, want) in cases {
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn extreme_values_do_not_panic() {
        assert!(!present(i64::MAX, Some(i64::MIN), i64::MAX));
        assert!(present(i64::MIN, Some(i64::MAX), 1));
        assert!(!present(i64::MIN, None, i64::MAX));
        assert!(present(i64::MAX, Some(i64::MAX), i64::MAX));
        assert!(!present(0, Some(i64::MIN), i64::MAX));
        assert!(!present(i64::MAX, Some(0), i64::MIN));
    }
}
