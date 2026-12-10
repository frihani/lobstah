//! What a button asks for, and its label. Pure.

use alloc::string::String;

use super::Outgoing;

/// What a button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Run one command of a run card.
    Run,
    /// Answer a permission card: index 1 is `Allow once`, index 0 is `Deny`.
    Perm,
    /// Answer a question card: the index is the option, counted from zero.
    Question,
    /// Answer a recover card: index 0 recovers, 1 leaves the task paused, 2 marks it done.
    Recover,
}

/// The most characters of one button label.
pub const LABEL_MAX: usize = 40;

/// The label of a button for one command line: redacted first, then cut to [`LABEL_MAX`] characters.
/// A command that redaction changed shows its redacted form. The cut never splits a character.
#[must_use]
pub fn label(command: &str) -> String {
    let redacted = Outgoing::new(command);
    let text: String = redacted.as_str().chars().take(LABEL_MAX).collect();
    if text.trim().is_empty() { String::from("(empty)") } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_cut_on_a_character_boundary() {
        let l = label(&"\u{e9}".repeat(60));
        assert_eq!(l.chars().count(), LABEL_MAX);
        assert_eq!(label("ls -la"), "ls -la");
        assert_eq!(label("  "), "(empty)");
    }

    #[test]
    fn a_label_redacts_before_it_cuts() {
        let key = alloc::format!("{}{}", "Bearer abcdef0123", "456789abcdef");
        for pad in [0, 20, 28, 33, 36, 39] {
            let l = label(&alloc::format!("{} {key}", "x".repeat(pad)));
            assert!(!l.contains("abcdef"), "{pad}: {l}");
            assert!(!l.contains("Bearer a"), "{pad}: {l}");
        }
        assert!(label(&key).contains("redacted"));
    }
}
