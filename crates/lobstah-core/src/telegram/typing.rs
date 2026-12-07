//! The typing indicator rules (Go `ShowsActivity`, `TypingRefreshInterval`). Pure: `now` is passed in.

use crate::state::{Runtime, Turn};
use crate::task::Lifecycle;

/// The `sendChatAction` action. Telegram shows it for about five seconds.
pub const ACTION: &str = "typing";
/// The time between two passes. Go refreshes every 4 s.
pub const PERIOD_MS: i64 = 4_000;
/// The most topics one pass reads from the store.
pub const PASS_MAX: usize = 20;
/// The most calls one tick makes.
pub const BATCH_MAX: usize = 2;
/// The longest quiet time after a 429.
pub const QUIET_CAP_MS: i64 = 60_000;

/// True when the task shows the indicator: open, a live or starting runtime, and a working turn or a start.
#[must_use]
pub const fn shows_activity(lifecycle: Lifecycle, runtime: Runtime, turn: Turn) -> bool {
    if !matches!(lifecycle, Lifecycle::Open) {
        return false;
    }
    match runtime {
        Runtime::Starting => true,
        Runtime::Live => matches!(turn, Turn::Working),
        _ => false,
    }
}

/// True when a new pass may start.
#[must_use]
pub const fn pass_due(now: i64, next_at: i64, quiet_until: i64) -> bool {
    now >= next_at && now >= quiet_until
}

/// The start time of the next pass.
#[must_use]
pub const fn next_pass(now: i64) -> i64 {
    now.saturating_add(PERIOD_MS)
}

/// How many of `pending` topics one tick sends to.
#[must_use]
pub const fn batch_len(pending: usize) -> usize {
    if pending < BATCH_MAX { pending } else { BATCH_MAX }
}

/// The end of the quiet time after a 429 with `retry_after` seconds.
#[must_use]
pub fn quiet_until(now: i64, retry_after_secs: u64) -> i64 {
    let ms = i64::try_from(retry_after_secs.saturating_mul(1000)).unwrap_or(i64::MAX).min(QUIET_CAP_MS);
    now.saturating_add(ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_working_or_starting_open_tasks_show_it() {
        use Runtime::{Interrupted, Live, Paused, Starting};
        let turns = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];
        for t in turns {
            assert_eq!(shows_activity(Lifecycle::Open, Live, t), t == Turn::Working, "{t:?}");
            assert!(shows_activity(Lifecycle::Open, Starting, t));
            for r in [Paused, Interrupted, Runtime::None] {
                assert!(!shows_activity(Lifecycle::Open, r, t));
            }
            for l in [Lifecycle::Done, Lifecycle::Archived] {
                assert!(!shows_activity(l, Live, t) && !shows_activity(l, Starting, t));
            }
        }
    }

    #[test]
    fn a_pass_waits_for_the_period_and_the_quiet_time() {
        assert!(pass_due(10_000, 10_000, 0));
        assert!(!pass_due(9_999, 10_000, 0));
        assert!(!pass_due(10_000, 10_000, 10_001));
        assert_eq!(next_pass(1_000), 5_000);
        assert_eq!(next_pass(i64::MAX), i64::MAX);
    }

    #[test]
    fn a_tick_sends_to_at_most_two_topics() {
        assert_eq!([batch_len(0), batch_len(1), batch_len(2), batch_len(9)], [0, 1, 2, 2]);
    }

    #[test]
    fn the_quiet_time_follows_retry_after_up_to_the_cap() {
        assert_eq!(quiet_until(1_000, 3), 4_000);
        assert_eq!(quiet_until(1_000, 0), 1_000);
        assert_eq!(quiet_until(1_000, 100_000), 61_000);
        assert_eq!(quiet_until(1_000, u64::MAX), 61_000);
        assert_eq!(quiet_until(i64::MAX, 5), i64::MAX);
    }
}
