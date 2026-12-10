//! The text of a permission card (SPEC 27, 46). The summary is redacted first, shown on one line and then cut.

use alloc::string::String;
use alloc::vec::Vec;

use super::outgoing::Outgoing;

/// The first line of the card.
pub const ASK_LINE: &str = "Claude asks for permission:";
/// The most characters of the summary line.
pub const SUMMARY_MAX: usize = 300;
/// The fixed line after an `Allow once` tap.
pub const ALLOWED_LINE: &str = "Allowed once.";
/// The fixed line after a `Deny` tap.
pub const DENIED_LINE: &str = "Denied.";
/// The answer to a tap that lost or does not match.
pub const ANSWERED_LINE: &str = "Already answered.";

/// The first line of the note for a request that Claude shows in the terminal.
pub const NOTE_LINE: &str = "Claude asks for permission in the terminal:";

/// The one-line summary: redacted first, white space folded to single spaces, then cut by character.
fn summary(tool: &str, detail: &str) -> Outgoing {
    let redacted = Outgoing::new(&alloc::format!("{tool}: {detail}"));
    let words: Vec<&str> = redacted.as_str().split_whitespace().collect();
    let line: String = words.join(" ").chars().take(SUMMARY_MAX).collect();
    Outgoing::new(&line)
}

/// The card text for `tool` and a short `detail` (a command line or a path).
///
/// Redaction comes first. Any run of white space, a line break included, becomes one space. The cut is by
/// character, so it never splits one. The whole tool input never comes here, only the detail line.
#[must_use]
pub fn card_text(tool: &str, detail: &str) -> Outgoing {
    Outgoing::lines(&[Outgoing::new(ASK_LINE), summary(tool, detail)])
}

/// The note text for a request shown in the terminal: the fixed line and the same summary as the card.
#[must_use]
pub fn note_text(tool: &str, detail: &str) -> Outgoing {
    Outgoing::lines(&[Outgoing::new(NOTE_LINE), summary(tool, detail)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_never_shows_and_a_long_command_is_cut() {
        let key = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
        let text = card_text("Bash", &alloc::format!("curl -H 'x-api-key: {key}' https://example.test"));
        assert!(!text.as_str().contains("abcdefghij"), "{}", text.as_str());
        let long = "a".repeat(1000);
        let cut = card_text("Bash", &long);
        assert_eq!(cut.as_str().chars().count(), ASK_LINE.chars().count() + 1 + SUMMARY_MAX);
        let accents = "é".repeat(1000);
        assert!(card_text("Write", &accents).as_str().ends_with('é'));
    }

    #[test]
    fn the_note_redacts_before_the_cut_and_has_no_buttons_text() {
        let key = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
        let text = note_text("Bash", &alloc::format!("curl -H 'x-api-key: {key}' https://example.test"));
        assert!(!text.as_str().contains("abcdefghij"), "{}", text.as_str());
        assert!(text.as_str().starts_with(NOTE_LINE));
        let near_cut = alloc::format!("{} {key}", "a".repeat(290));
        assert!(!note_text("Bash", &near_cut).as_str().contains("sk-ant"));
    }

    #[test]
    fn the_note_summary_is_one_line_of_at_most_300_characters() {
        let text = note_text("Bash", "echo a\n  echo b");
        assert_eq!(text.as_str(), "Claude asks for permission in the terminal:\nBash: echo a echo b");
        let cut = note_text("Bash", &"a".repeat(1000));
        assert_eq!(cut.as_str().chars().count(), NOTE_LINE.chars().count() + 1 + SUMMARY_MAX);
        assert_eq!(note_text("Write", "x").as_str().lines().count(), 2);
    }

    #[test]
    fn a_multi_line_command_shows_on_one_line() {
        let text = card_text("Bash", "echo a\n  echo b\n\techo c");
        assert_eq!(text.as_str(), "Claude asks for permission:\nBash: echo a echo b echo c");
    }
}
