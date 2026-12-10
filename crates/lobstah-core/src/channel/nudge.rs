//! The fixed lines of the reminder nudge (SPEC 68.8) and the due rule of the topic sweep (SPEC 28). Pure: no clock.

use alloc::format;
use alloc::string::String;

use super::outgoing::Outgoing;
use crate::reminder;
use crate::task::Lifecycle;

/// The prompt is cut to this many bytes, after redaction, on a character boundary.
pub const PROMPT_CUT_BYTES: usize = 120;

/// The most topics one sweep run queues for closing.
pub const SWEEP_MAX: usize = 20;

fn cut(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len()); // no-mut: steps back to a character boundary
    while end > 0 && !text.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    text.get(..end).unwrap_or("")
}

/// The nudge text. The prompt is redacted first and cut after, so a cut never leaves part of a secret.
#[must_use]
pub fn nudge_text(prompt: &str, reason: &str) -> String {
    let safe = Outgoing::new(reminder::strip(prompt));
    Outgoing::new(&format!("Reminder \"{}\" is due but {reason}", cut(safe.as_str(), PROMPT_CUT_BYTES))).as_str().into()
}

/// The reason for a task that needs recovery.
#[must_use]
pub fn recovery_reason(title: &str, short_id: &str) -> String {
    format!(
        "the task \"{title}\" was interrupted while Claude was working and needs recovery before it can be delivered. Run `lobstah recover {short_id}` to review it."
    )
}

/// The reason for a task whose last turn failed.
#[must_use]
pub fn failed_reason(title: &str, short_id: &str) -> String {
    format!(
        "the last turn in task \"{title}\" failed, so nothing was delivered. Run `lobstah attach {short_id}` and fix the error. The reminder is delivered on the next run after that."
    )
}

/// True when a DONE or ARCHIVED task has been finished for longer than the window. A window of zero or less is off.
#[must_use]
pub const fn sweep_due(lifecycle: Lifecycle, finished_s: i64, now_s: i64, window_s: i64) -> bool {
    matches!(lifecycle, Lifecycle::Done | Lifecycle::Archived)
        && window_s > 0
        && now_s.saturating_sub(finished_s) > window_s
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    const SECRET: &str = concat!("Bear", "er abcdef0123456789abcdef");

    #[test]
    fn the_text_has_the_fixed_shape() {
        assert_eq!(nudge_text("check it", "x."), "Reminder \"check it\" is due but x.");
    }

    #[test]
    fn redaction_comes_before_the_cut() {
        let prompt = format!("{} {SECRET}", "x".repeat(100));
        let text = nudge_text(&prompt, "r");
        assert!(text.contains("[redacted]"), "{text}");
        assert!(!text.contains("abcdef01"), "{text}");
        let near = format!("{} {SECRET}", "x".repeat(112));
        assert!(!nudge_text(&near, "r").contains("abcdef01"));
    }

    #[test]
    fn the_cut_is_120_bytes_on_a_character_boundary() {
        let prompt = format!("a{}", "\u{20ac}".repeat(100));
        let text = nudge_text(&prompt, "r");
        let shown = text.strip_prefix("Reminder \"").and_then(|t| t.strip_suffix("\" is due but r")).unwrap_or("");
        assert_eq!(shown.len(), 118);
        assert!(shown.ends_with('\u{20ac}'));
        assert_eq!(cut("abc", 120), "abc");
        assert_eq!(cut("\u{20ac}", 2), "");
    }

    #[test]
    fn the_reasons_are_verbatim() {
        assert_eq!(
            recovery_reason("T", "abc123"),
            "the task \"T\" was interrupted while Claude was working and needs recovery before it can be delivered. Run `lobstah recover abc123` to review it."
        );
        assert!(
            failed_reason("T", "abc123").starts_with("the last turn in task \"T\" failed, so nothing was delivered.")
        );
        assert!(failed_reason("T", "abc123").ends_with("The reminder is delivered on the next run after that."));
        assert_eq!(SWEEP_MAX.to_string(), "20");
    }

    #[test]
    fn the_sweep_rule_has_an_edge_an_off_switch_and_two_states() {
        let (now, window) = (10_000, 100);
        assert!(!sweep_due(Lifecycle::Done, now - 100, now, window));
        assert!(sweep_due(Lifecycle::Done, now - 101, now, window));
        assert!(sweep_due(Lifecycle::Archived, now - 101, now, window));
        assert!(!sweep_due(Lifecycle::Open, 0, now, window));
        assert!(!sweep_due(Lifecycle::Done, 0, now, 0));
        assert!(!sweep_due(Lifecycle::Done, 0, now, -5));
        assert!(sweep_due(Lifecycle::Done, i64::MIN, i64::MAX, 1));
    }
}
