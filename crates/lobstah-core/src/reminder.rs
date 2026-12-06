//! The reminder prompt wrapper (SPEC 68.3) and the reminder short id (SPEC 68.2).

use alloc::format;
use alloc::string::String;

/// The fixed text before the user's prompt.
pub const WRAPPER: &str = "This is a scheduled reminder. If nothing meaningful has changed since it was set, reply briefly and stop -- do not go looking for new work.";

/// The wrapper, a blank line, and the prompt trimmed of leading and trailing whitespace.
#[must_use]
pub fn wrap(prompt: &str) -> String {
    format!("{WRAPPER}\n\n{}", prompt.trim())
}

/// The prompt without the wrapper. Text that does not start with the wrapper and a blank line is returned as it is.
#[must_use]
pub fn strip(stored: &str) -> &str {
    stored.strip_prefix(WRAPPER).and_then(|rest| rest.strip_prefix("\n\n")).unwrap_or(stored)
}

/// The first six characters of the id with dashes removed.
#[must_use]
pub fn short_id(id: &str) -> String {
    id.chars().filter(|c| *c != '-').take(6).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_trims_and_strip_undoes_it() {
        let w = wrap("  \n check the build \t");
        assert_eq!(w, format!("{WRAPPER}\n\ncheck the build"));
        assert_eq!(strip(&w), "check the build");
    }

    #[test]
    fn strip_leaves_other_text_alone() {
        assert_eq!(strip("plain text"), "plain text");
        assert_eq!(strip(WRAPPER), WRAPPER);
        assert_eq!(strip(&format!("{WRAPPER}\nno blank line")), format!("{WRAPPER}\nno blank line"));
        assert_eq!(strip(""), "");
    }

    #[test]
    fn strip_removes_one_wrapper_only() {
        let twice = wrap(&wrap("x"));
        assert_eq!(strip(&twice), wrap("x"));
    }

    #[test]
    fn the_short_id_drops_dashes_and_takes_six() {
        assert_eq!(short_id("1a2b3c4d-5e6f-4000-8000-000000000001"), "1a2b3c");
        assert_eq!(short_id("ab-cd"), "abcd");
    }
}
