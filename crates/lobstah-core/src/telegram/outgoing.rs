//! Outgoing text. The only constructor redacts, so no raw text can reach the outbox or the wire.
//! The split follows SPEC 81.4 rule 5, counted in UTF-16 code units as Telegram counts.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::redact::redact;

/// The most UTF-16 code units in one Telegram message.
pub const MESSAGE_UNITS: usize = 4096;

/// Text that has passed `redact`. There is no other way to make one.
#[derive(Clone, PartialEq, Eq)]
pub struct Outgoing(String);

impl Outgoing {
    /// Redacts `raw` and keeps the result.
    #[must_use]
    pub fn new(raw: &str) -> Self {
        Self(redact(raw))
    }

    /// Joins parts that have each passed `redact`, one per line. It does not redact again, so a key at the end
    /// of one part never reaches into the next. The type keeps the proof: every byte came from a redacted part.
    #[must_use]
    pub fn lines(parts: &[Self]) -> Self {
        let mut out = String::new(); // no-mut: built part by part
        for (n, part) in parts.iter().enumerate() {
            if n > 0 {
                out.push('\n');
            }
            out.push_str(part.as_str());
        }
        Self(out)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The text is not shown, only its length, so a log or a failed assert never holds a message.
impl fmt::Debug for Outgoing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Outgoing({} bytes)", self.0.len())
    }
}

/// The length of `text` in UTF-16 code units.
#[must_use]
pub fn utf16_len(text: &str) -> usize {
    text.chars().fold(0_usize, |n, c| n.saturating_add(c.len_utf16()))
}

/// The byte index where the longest prefix of at most `max` units ends. It is always a char boundary.
fn window_end(text: &str, max: usize) -> usize {
    let mut units = 0_usize; // no-mut: counts up
    for (i, c) in text.char_indices() {
        let next = units.saturating_add(c.len_utf16());
        if next > max {
            return i;
        }
        units = next;
    }
    text.len()
}

/// The end of a sentence inside `win`: the index after the last `.`, `!` or `?` that a space follows.
fn sentence_end(win: &str) -> Option<usize> {
    win.char_indices()
        .filter(|(_, c)| matches!(c, '.' | '!' | '?'))
        .filter_map(|(i, c)| {
            let after = i.saturating_add(c.len_utf8());
            win.get(after..)?.chars().next().filter(|n| n.is_whitespace()).map(|_| after)
        })
        .next_back()
}

/// The break order of SPEC 81.4: paragraph, newline, sentence, whitespace, then a hard cut.
fn cut_at(win: &str) -> usize {
    let positive = |i: &usize| *i > 0;
    win.rfind("\n\n")
        .filter(positive)
        .or_else(|| win.rfind('\n').filter(positive))
        .or_else(|| sentence_end(win).filter(positive))
        .or_else(|| win.rfind(char::is_whitespace).filter(positive))
        .unwrap_or(win.len())
}

/// Removes one fence that wraps the whole text. A text with a second fence inside is left alone.
fn unwrap_fence(text: &str) -> &str {
    let trimmed = text.trim();
    let Some(inner) = trimmed.strip_prefix("```").and_then(|t| t.strip_suffix("```")) else { return text };
    let Some((info, body)) = inner.split_once('\n') else { return text };
    if info.chars().any(char::is_whitespace) || body.contains("```") {
        return text;
    }
    body.trim_end_matches('\n')
}

/// Splits `text` into chunks of at most `max_units` UTF-16 units, in order. A chunk never cuts a surrogate pair.
/// A fence around the whole text is removed first. A fence that is cut stays cut: the text is plain.
#[must_use]
pub fn split(text: &Outgoing, max_units: usize) -> Vec<Outgoing> {
    let max = max_units.max(2);
    let mut rest = unwrap_fence(text.as_str()); // no-mut: shrinks as chunks leave
    let mut out = Vec::new(); // no-mut: filled chunk by chunk
    while !rest.is_empty() {
        if utf16_len(rest) <= max {
            if !rest.trim().is_empty() {
                out.push(Outgoing(String::from(rest)));
            }
            break;
        }
        let win = rest.get(..window_end(rest, max)).unwrap_or(rest);
        let (head, tail) = rest.split_at_checked(cut_at(win)).unwrap_or((rest, ""));
        if !head.trim_end().is_empty() {
            out.push(Outgoing(String::from(head.trim_end())));
        }
        rest = tail.trim_start();
    }
    out.retain(|c| !c.as_str().trim().is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunks(text: &str, max: usize) -> Vec<String> {
        split(&Outgoing::new(text), max).iter().map(|o| String::from(o.as_str())).collect()
    }

    #[test]
    fn the_constructor_redacts() {
        let o = Outgoing::new("Bearer abcdef0123456789abcdef");
        assert!(!o.as_str().contains("abcdef0123"));
        assert!(o.as_str().contains("redacted"));
    }

    #[test]
    fn lines_join_redacted_parts_without_a_second_pass() {
        let parts = [Outgoing::new("a1b2c3 password:"), Outgoing::new("d4e5f6 idle"), Outgoing::new("c7d8e9 x")];
        let joined = Outgoing::lines(&parts);
        assert_eq!(joined.as_str(), "a1b2c3 password:\nd4e5f6 idle\nc7d8e9 x");
        assert_eq!(Outgoing::new(joined.as_str()).as_str(), "a1b2c3 password:\n[redacted] idle\nc7d8e9 x");
        assert_eq!(Outgoing::lines(&[]).as_str(), "");
        assert_eq!(Outgoing::lines(&parts[..1]).as_str(), "a1b2c3 password:");
    }

    #[test]
    fn debug_shows_no_text() {
        let o = Outgoing::new("hello world");
        assert!(!alloc::format!("{o:?}").contains("hello"));
    }

    #[test]
    fn a_short_text_is_one_chunk_and_an_empty_text_none() {
        assert_eq!(chunks("hi", 10), ["hi"]);
        assert!(chunks("", 10).is_empty());
    }

    #[test]
    fn the_break_order_is_paragraph_newline_sentence_space_hard() {
        assert_eq!(chunks("aaa bbb\n\nccc ddd", 12), ["aaa bbb", "ccc ddd"]);
        assert_eq!(chunks("aaa bbb\nccc. ddd", 12), ["aaa bbb", "ccc. ddd"]);
        assert_eq!(chunks("aa. bbb ccc dd", 10), ["aa.", "bbb ccc dd"]);
        assert_eq!(chunks("aaaa bbbb cccc", 10), ["aaaa bbbb", "cccc"]);
        assert_eq!(chunks("abcdefghijkl", 5), ["abcde", "fghij", "kl"]);
    }

    #[test]
    fn units_are_utf16_and_a_surrogate_pair_stays_whole() {
        let emoji = "\u{1F600}";
        assert_eq!(utf16_len(emoji), 2);
        let text = emoji.repeat(5);
        let parts = chunks(&text, 5);
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| utf16_len(p) <= 5 && p.chars().all(|c| c == '\u{1F600}')));
        assert_eq!(parts.concat(), text);
    }

    #[test]
    fn nine_thousand_characters_make_three_chunks_of_at_most_4096() {
        let parts = chunks(&"x".repeat(9000), MESSAGE_UNITS);
        assert_eq!(parts.iter().map(|p| utf16_len(p)).collect::<Vec<_>>(), [4096, 4096, 808]);
    }

    #[test]
    fn a_fence_around_the_whole_text_is_removed() {
        assert_eq!(chunks("```rust\nlet a = 1;\n```", 100), ["let a = 1;"]);
        assert_eq!(chunks("```\nx\n```\nmore\n```\ny\n```", 100).len(), 1);
        assert!(chunks("```\nx\n```\nmore\n```\ny\n```", 100)[0].starts_with("```"));
        assert_eq!(chunks("```not a fence```", 100), ["```not a fence```"]);
    }

    #[test]
    fn a_text_of_only_whitespace_gives_no_chunk() {
        for text in [" ", "\n\n  \t", "   \n"] {
            assert!(chunks(text, 10).is_empty(), "{text:?}");
        }
        assert!(chunks(&" ".repeat(9000), MESSAGE_UNITS).is_empty());
    }

    #[test]
    fn the_boundary_is_4096_units_exactly() {
        assert_eq!(chunks(&"x".repeat(4096), MESSAGE_UNITS).len(), 1);
        let parts = chunks(&"x".repeat(4097), MESSAGE_UNITS);
        assert_eq!(parts.iter().map(|p| utf16_len(p)).collect::<Vec<_>>(), [4096, 1]);
    }

    #[test]
    fn an_emoji_across_the_4096_boundary_moves_whole_to_the_next_chunk() {
        let text = alloc::format!("{}{}{}", "x".repeat(4095), "\u{1F600}", "y");
        let parts = chunks(&text, MESSAGE_UNITS);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], "x".repeat(4095));
        assert_eq!(parts[1], "\u{1F600}y");
        assert!(parts.iter().all(|p| utf16_len(p) <= MESSAGE_UNITS));
    }

    #[test]
    fn chunks_joined_equal_the_input_when_no_break_whitespace_was_trimmed() {
        let text = "ab".repeat(5000);
        assert_eq!(chunks(&text, MESSAGE_UNITS).concat(), text);
        let wide = "\u{1F600}x".repeat(3000);
        assert_eq!(chunks(&wide, MESSAGE_UNITS).concat(), wide);
    }

    #[test]
    fn a_tiny_limit_still_ends() {
        assert_eq!(chunks("\u{1F600}\u{1F600}", 1).len(), 2);
    }
}
