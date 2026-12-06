//! Input routing (SPEC 22) and the injection marker text (SPEC 23). Pure rules: no IO, no clock.

use crate::recur::parse_due;
use crate::state::{Recovery, Runtime, Turn};
use crate::task::Lifecycle;
use alloc::string::String;

/// Most pending inputs one task holds. A send past it is refused.
pub const QUEUE_MAX: usize = 100;

/// Seconds a marker lives. The spec says "short"; this build uses 10 minutes.
pub const MARKER_TTL_SECS: i64 = 600;

/// Sources a queued input or a marker may carry.
pub const SOURCES: [&str; 4] = ["desktop", "telegram", "reminder", "recovery"];

/// What a send into a task does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Paste now.
    Inject,
    /// Append to the queue.
    Queue,
    /// The task is done or archived. The owner must reopen it first.
    NeedsReopen,
    /// The task was interrupted mid-turn. The owner must choose recovery first.
    NeedsRecovery,
    /// There is no live Claude. Resume it, then paste.
    ResumeThenInject,
    /// The last turn failed. Queue, and offer retry controls.
    QueueWithError,
}

impl Route {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inject => "inject",
            Self::Queue => "queue",
            Self::NeedsReopen => "needs_reopen",
            Self::NeedsRecovery => "needs_recovery",
            Self::ResumeThenInject => "resume_then_inject",
            Self::QueueWithError => "queue_with_error",
        }
    }
}

/// Picks the route. The first matching rule of SPEC 22 wins: done, interrupted work, no live runtime, then the turn.
#[must_use]
pub fn route(lifecycle: Lifecycle, recovery: Recovery, turn: Turn, runtime: Runtime) -> Route {
    if lifecycle != Lifecycle::Open {
        Route::NeedsReopen
    } else if recovery == Recovery::InterruptedWork {
        Route::NeedsRecovery
    } else if runtime != Runtime::Live {
        Route::ResumeThenInject
    } else {
        match turn {
            Turn::New | Turn::Waiting => Route::Inject,
            Turn::Working | Turn::Question | Turn::Permission => Route::Queue,
            Turn::Error => Route::QueueWithError,
        }
    }
}

/// True for a source this build accepts.
#[must_use]
pub fn source_ok(source: &str) -> bool {
    SOURCES.contains(&source)
}

/// A text a paste can carry: not blank, at most `max` bytes, no control character except newline and tab.
/// An escape byte could end the bracketed paste early, so it is refused.
#[must_use]
pub fn text_ok(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && !text.chars().any(|c| (c.is_control() && c != '\n' && c != '\t') || c == '\u{feff}')
}

/// Line ends become `\n`, and the ends are trimmed. Nothing else changes.
#[must_use]
pub fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").trim().into()
}

const OPEN: &str = "<pasted_content id=\"";
const CLOSE: &str = "</pasted_content>";

/// Removes one `<pasted_content id="...">...</pasted_content>` envelope that wraps the whole text.
/// Anything else is returned as is. The spec gives no exact form; this is the assumed one.
#[must_use]
pub fn strip_envelope(text: &str) -> &str {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix(OPEN) else { return text };
    let Some((id, body)) = rest.split_once("\">") else { return text };
    if id.contains(['"', '<', '>', '\n']) {
        return text;
    }
    let Some(inner) = body.strip_suffix(CLOSE) else { return text };
    inner.strip_prefix('\n').unwrap_or(inner)
}

/// The marker text of a prompt Claude reported: envelope stripped, then normalized.
#[must_use]
pub fn marker_text(reported: &str) -> String {
    normalize(strip_envelope(reported))
}

/// True when the marker made at `created` is older than the TTL at `now`. Times are RFC 3339 UTC.
/// Only minutes are read, so the age is exact to a minute. A time that does not parse counts as expired.
#[must_use]
pub fn marker_expired(created: &str, now: &str) -> bool {
    match (parse_due(created.get(..16).unwrap_or("")), parse_due(now.get(..16).unwrap_or(""))) {
        (Ok(a), Ok(b)) => b - a > MARKER_TTL_SECS,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Lifecycle::{Archived, Done, Open};
    use Recovery::{InterruptedWork, Recovering, Resumable};
    use Runtime::{Interrupted, Live, Paused, Starting};

    fn go(l: Lifecycle, rec: Recovery, t: Turn, rt: Runtime) -> Route {
        route(l, rec, t, rt)
    }

    #[test]
    fn done_or_archived_needs_reopen_before_anything_else() {
        for l in [Done, Archived] {
            for t in [Turn::Working, Turn::Waiting, Turn::Error] {
                assert_eq!(go(l, InterruptedWork, t, Live), Route::NeedsReopen);
            }
        }
    }

    #[test]
    fn interrupted_work_needs_recovery() {
        for rt in [Live, Paused, Interrupted] {
            assert_eq!(go(Open, InterruptedWork, Turn::Waiting, rt), Route::NeedsRecovery);
        }
    }

    #[test]
    fn a_waiting_live_task_injects() {
        for t in [Turn::Waiting, Turn::New] {
            assert_eq!(go(Open, Recovery::None, t, Live), Route::Inject);
        }
    }

    #[test]
    fn a_task_without_a_live_runtime_resumes_first() {
        for rt in [Paused, Starting, Interrupted, Runtime::None] {
            for rec in [Recovery::None, Resumable, Recovering] {
                assert_eq!(go(Open, rec, Turn::Waiting, rt), Route::ResumeThenInject);
            }
        }
    }

    #[test]
    fn working_question_and_permission_queue() {
        for t in [Turn::Working, Turn::Question, Turn::Permission] {
            assert_eq!(go(Open, Recovery::None, t, Live), Route::Queue);
        }
    }

    #[test]
    fn an_error_turn_queues_with_the_error_route() {
        assert_eq!(go(Open, Recovery::None, Turn::Error, Live), Route::QueueWithError);
    }

    #[test]
    fn route_names_are_distinct() {
        let all = [
            Route::Inject,
            Route::Queue,
            Route::NeedsReopen,
            Route::NeedsRecovery,
            Route::ResumeThenInject,
            Route::QueueWithError,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.as_str(), b.as_str());
            }
        }
    }

    #[test]
    fn text_and_source_rules() {
        assert!(text_ok("a\nb\tc é 🦞 $(x) `y` \"z\" -h;", 100));
        for bad in ["", "  \n", "a\u{1b}[201~b", "a\rb", "a\u{0}b", "\u{feff}a"] {
            assert!(!text_ok(bad, 100), "{bad:?}");
        }
        assert!(!text_ok("abcd", 3));
        assert!(source_ok("reminder") && source_ok("telegram") && !source_ok("x") && !source_ok(""));
    }

    #[test]
    fn normalize_fixes_line_ends_and_trims() {
        assert_eq!(normalize("  a\r\nb\rc \n"), "a\nb\nc");
        assert_eq!(normalize("a  b"), "a  b");
    }

    #[test]
    fn the_envelope_is_stripped_only_when_it_wraps_the_whole_text() {
        assert_eq!(strip_envelope("<pasted_content id=\"p1\">\nhello\nworld</pasted_content>"), "hello\nworld");
        assert_eq!(strip_envelope("  <pasted_content id=\"p1\">hi</pasted_content>\n"), "hi");
        for same in [
            "hi",
            "x <pasted_content id=\"p1\">hi</pasted_content>",
            "<pasted_content id=\"p1\">hi",
            "<pasted_content id=p1>hi</pasted_content>",
            "<pasted_content id=\"a\"b\">hi</pasted_content>",
        ] {
            assert_eq!(strip_envelope(same), same);
        }
    }

    #[test]
    fn a_wrapped_report_matches_the_injected_text() {
        let sent = "line one\r\nline two ";
        assert_eq!(marker_text("<pasted_content id=\"7\">\nline one\nline two</pasted_content>"), normalize(sent));
        assert_eq!(marker_text("line one\nline two"), normalize(sent));
    }

    #[test]
    fn a_marker_expires_after_ten_minutes() {
        let t = "2030-01-02T03:04:05Z";
        assert!(!marker_expired(t, "2030-01-02T03:04:59Z"));
        assert!(!marker_expired(t, "2030-01-02T03:14:05Z"));
        assert!(marker_expired(t, "2030-01-02T03:15:05Z"));
        assert!(marker_expired("junk", t));
        assert!(!marker_expired(t, "2030-01-02T03:04:05Z"));
    }
}
