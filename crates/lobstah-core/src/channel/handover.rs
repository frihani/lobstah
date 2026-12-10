//! Active hand-over (SPEC 26): a card that waits for a tap moves to the terminal when the owner comes there.
//! A pure rule on plain numbers. The Go base re-checks presence every second (`presenceCheckInterval`,
//! internal/app/interaction.go:162) and the first check comes one second after the wait starts (line 296).

/// Seconds after the card opens in which terminal input never hands the card over. It is Go's first check delay.
pub const GRACE_S: i64 = 1;

/// True when the card must move to the terminal.
///
/// The newest client activity must be newer than the card plus [`GRACE_S`], and inside the presence window
/// (`window_s`, the Go rule `now - activity <= window` at line 180). A zero window, no activity or older
/// activity keeps the card waiting.
#[must_use]
pub fn hand_over(created_s: i64, newest_activity_s: Option<i64>, now_s: i64, window_s: i64) -> bool {
    let Some(activity) = newest_activity_s else { return false };
    if activity <= created_s.saturating_add(GRACE_S) {
        return false;
    }
    crate::presence::present(now_s, Some(activity), window_s)
}

#[cfg(test)]
mod tests {
    use super::{GRACE_S, hand_over};

    #[test]
    fn the_rule_follows_the_table() {
        let cases = [
            ("no activity", hand_over(100, None, 200, 300), false),
            ("activity before the card", hand_over(100, Some(50), 200, 300), false),
            ("activity at the card", hand_over(100, Some(100), 200, 300), false),
            ("activity at the grace edge", hand_over(100, Some(100 + GRACE_S), 200, 300), false),
            ("one second past the grace", hand_over(100, Some(102), 200, 300), true),
            ("presence off", hand_over(100, Some(150), 200, 0), false),
            ("presence negative", hand_over(100, Some(150), 200, -1), false),
            ("activity outside the window", hand_over(100, Some(150), 1000, 300), false),
            ("activity on the window edge", hand_over(100, Some(150), 450, 300), true),
            ("future activity", hand_over(100, Some(900), 200, 300), true),
        ];
        for (name, got, want) in cases {
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn extreme_values_do_not_panic() {
        assert!(!hand_over(i64::MAX, Some(i64::MAX), i64::MAX, i64::MAX));
        assert!(!hand_over(i64::MIN, Some(i64::MIN), 0, 1));
        assert!(!hand_over(0, Some(5), i64::MAX, 1));
    }
}
