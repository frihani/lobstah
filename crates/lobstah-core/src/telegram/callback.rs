//! Callback data of an inline button (the Bot API allows 64 bytes).
//!
//! Form: `<action>:<card id>:<index>`, for example `r:12:0` for the first button of run card 12. The card id is a
//! number the daemon made. The data never holds a command line, a title, a task id or any message text.

use alloc::format;
use alloc::string::String;

use crate::channel::Outgoing;

/// The most bytes the Bot API takes for one callback data.
pub const DATA_MAX: usize = 64;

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

impl Action {
    const fn letter(self) -> char {
        match self {
            Self::Run => 'r',
            Self::Perm => 'p',
            Self::Question => 'q',
            Self::Recover => 'c',
        }
    }
}

/// A parsed callback data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Callback {
    pub action: Action,
    pub card_id: u64,
    pub index: u32,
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

/// The data of one button. At most 33 bytes for the largest ids.
#[must_use]
pub fn encode(action: Action, card_id: u64, index: u32) -> String {
    format!("{}:{card_id}:{index}", action.letter())
}

fn number<T: core::str::FromStr>(part: &str) -> Option<T> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

/// The callback of `data`, or `None` for anything that `encode` does not make.
#[must_use]
pub fn parse(data: &str) -> Option<Callback> {
    if data.len() > DATA_MAX || !data.is_ascii() {
        return None;
    }
    let mut parts = data.split(':'); // no-mut: next() advances the split iterator
    let action = match parts.next()? {
        "r" => Action::Run,
        "p" => Action::Perm,
        "q" => Action::Question,
        "c" => Action::Recover,
        _ => return None,
    };
    let card_id = number::<u64>(parts.next()?)?;
    let index = number::<u32>(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some(Callback { action, card_id, index })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_round_trips() {
        for (card, index) in [(0, 0), (1, 2), (12, 0), (u64::MAX, u32::MAX)] {
            let data = encode(Action::Run, card, index);
            assert_eq!(parse(&data), Some(Callback { action: Action::Run, card_id: card, index }), "{data}");
        }
    }

    #[test]
    fn a_recover_value_round_trips_and_bad_input_is_refused() {
        assert_eq!(encode(Action::Recover, 7, 2), "c:7:2");
        assert_eq!(parse("c:7:2"), Some(Callback { action: Action::Recover, card_id: 7, index: 2 }));
        assert!(encode(Action::Recover, u64::MAX, u32::MAX).len() <= DATA_MAX);
        for bad in ["c:7", "c:7:2:1", "c::2", "c:7:", "c:-1:0", "C:7:2", "x:7:2", "c:7:2 ", "c:+7:2", ""] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        assert_eq!(parse(&alloc::format!("c:{}:0", "9".repeat(70))), None);
    }

    #[test]
    fn the_largest_values_fit_the_bound() {
        assert!(encode(Action::Run, u64::MAX, u32::MAX).len() <= DATA_MAX);
        assert_eq!(encode(Action::Run, 12, 0), "r:12:0");
    }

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

    #[test]
    fn anything_else_is_none() {
        let long = alloc::format!("r:1:{}", "1".repeat(70));
        let cases = [
            "",
            "r",
            "r:",
            "r:1",
            "r:1:",
            "r::1",
            ":1:1",
            "x:1:1",
            "R:1:1",
            "r:1:a",
            "r:a:1",
            "r:-1:1",
            "r:1:-1",
            "r:+1:1",
            "r:1:1:1",
            "r:1:1:",
            " r:1:1",
            "r:1:1 ",
            "r:18446744073709551616:1",
            "r:1:4294967296",
            "r:\u{661}:1",
            "r:1:\u{e9}",
            &long,
        ];
        for data in cases {
            assert_eq!(parse(data), None, "{data:?}");
        }
    }
}
