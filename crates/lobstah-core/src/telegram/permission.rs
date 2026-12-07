//! The text of a permission card (SPEC 27, 46). The summary is redacted first, shown on one line and then cut.

use alloc::string::String;
use alloc::vec::Vec;

use super::Outgoing;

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

/// The card text for `tool` and a short `detail` (a command line or a path).
///
/// Redaction comes first. Any run of white space, a line break included, becomes one space. The cut is by
/// character, so it never splits one. The whole tool input never comes here, only the detail line.
#[must_use]
pub fn card_text(tool: &str, detail: &str) -> Outgoing {
    let redacted = Outgoing::new(&alloc::format!("{tool}: {detail}"));
    let words: Vec<&str> = redacted.as_str().split_whitespace().collect();
    let line: String = words.join(" ").chars().take(SUMMARY_MAX).collect();
    Outgoing::lines(&[Outgoing::new(ASK_LINE), Outgoing::new(&line)])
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
    fn a_multi_line_command_shows_on_one_line() {
        let text = card_text("Bash", "echo a\n  echo b\n\techo c");
        assert_eq!(text.as_str(), "Claude asks for permission:\nBash: echo a echo b echo c");
    }
}
