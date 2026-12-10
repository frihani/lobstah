//! Callback data of an inline button (the Bot API allows 64 bytes).
//!
//! Form: `<action>:<card id>:<index>`, for example `r:12:0` for the first button of run card 12. The card id is a
//! number the daemon made. The data never holds a command line, a title, a task id or any message text.

use lobstah_core::channel::button::Action;

/// The most bytes the Bot API takes for one callback data.
pub const DATA_MAX: usize = 64;

const fn letter(action: Action) -> char {
    match action {
        Action::Run => 'r',
        Action::Perm => 'p',
        Action::Question => 'q',
        Action::Recover => 'c',
    }
}

/// A parsed callback data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Callback {
    pub action: Action,
    pub card_id: u64,
    pub index: u32,
}

/// The data of one button. At most 33 bytes for the largest ids.
#[must_use]
pub fn encode(action: Action, card_id: u64, index: u32) -> String {
    format!("{}:{card_id}:{index}", letter(action))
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
        assert_eq!(parse(&format!("c:{}:0", "9".repeat(70))), None);
    }

    #[test]
    fn the_largest_values_fit_the_bound() {
        assert!(encode(Action::Run, u64::MAX, u32::MAX).len() <= DATA_MAX);
        assert_eq!(encode(Action::Run, 12, 0), "r:12:0");
    }

    #[test]
    fn anything_else_is_none() {
        let long = format!("r:1:{}", "1".repeat(70));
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
