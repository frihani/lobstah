//! Forum topic titles (SPEC 28, "Topic naming"): the tick prefix, the length limit and the cleaning.

use alloc::string::String;

use super::outgoing::Outgoing;

/// The prefix of a done or archived task. SPEC 28 uses the check mark and a space.
pub const DONE_PREFIX: &str = "\u{2713} ";
/// The prefix of a deleted task: the wastebasket and a space (SPEC 31.1).
pub const DELETED_PREFIX: &str = "\u{1F5D1} ";
/// The most UTF-16 units a topic name keeps. Telegram's limit is 128 characters. Whether it counts UTF-16 units is
/// not verified, so the stricter rule applies.
pub const TITLE_UNITS: usize = 128;
const FALLBACK: &str = "Untitled";

/// What a task's topic shows. Archived is the only phase that closes the topic (SPEC 28, "Closing a topic").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Active,
    Done,
    Archived,
}

impl Phase {
    #[must_use]
    pub const fn has_tick(self) -> bool {
        !matches!(self, Self::Active)
    }

    #[must_use]
    pub const fn closed(self) -> bool {
        matches!(self, Self::Archived)
    }
}

/// A topic name that has passed `redact`, lost its control characters and fits the limit.
#[derive(Clone, PartialEq, Eq)]
pub struct Title(String);

impl core::fmt::Debug for Title {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Title({} bytes)", self.0.len())
    }
}

impl Title {
    /// Redacts, turns each run of control characters into one space, trims, adds the tick for a finished
    /// phase and cuts to 128 UTF-16 units on a character boundary. An empty title becomes `Untitled`.
    #[must_use]
    pub fn new(raw: &str, phase: Phase) -> Self {
        Self::within(raw, phase, TITLE_UNITS)
    }

    /// Like `new`, with the title limit of one channel in UTF-16 units.
    #[must_use]
    pub fn within(raw: &str, phase: Phase, max_units: usize) -> Self {
        Self::build(raw, if phase.has_tick() { DONE_PREFIX } else { "" }, max_units)
    }

    /// The title of a deleted task: the same cleaning with the wastebasket prefix.
    #[must_use]
    pub fn deleted(raw: &str) -> Self {
        Self::deleted_within(raw, TITLE_UNITS)
    }

    /// Like `deleted`, with the title limit of one channel in UTF-16 units.
    #[must_use]
    pub fn deleted_within(raw: &str, max_units: usize) -> Self {
        Self::build(raw, DELETED_PREFIX, max_units)
    }

    fn build(raw: &str, prefix: &str, max_units: usize) -> Self {
        let safe = Outgoing::new(raw);
        let mut spaced = String::new(); // no-mut: built piece by piece
        let mut gap = false; // no-mut: tracks a run of control characters
        for c in safe.as_str().chars() {
            if c.is_control() {
                gap = true;
            } else {
                if gap && !spaced.is_empty() {
                    spaced.push(' ');
                }
                gap = false;
                spaced.push(c);
            }
        }
        let base = spaced.trim();
        let base = if base.is_empty() { FALLBACK } else { base };
        let mut cut = String::new(); // no-mut: built piece by piece
        let mut units = 0_usize; // no-mut: counts up
        for c in prefix.chars().chain(base.chars()) {
            units = units.saturating_add(c.len_utf16());
            if units > max_units {
                break;
            }
            cut.push(c);
        }
        Self(cut)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phase_sets_the_tick_and_the_close() {
        let rows = [(Phase::Active, false, false), (Phase::Done, true, false), (Phase::Archived, true, true)];
        for (p, tick, closed) in rows {
            assert_eq!((p.has_tick(), p.closed()), (tick, closed), "{p:?}");
        }
    }

    #[test]
    fn titles_follow_the_rules() {
        let long = "a".repeat(300);
        let cases = [
            ("AcmeCo guard", Phase::Active, "AcmeCo guard"),
            ("AcmeCo guard", Phase::Done, "\u{2713} AcmeCo guard"),
            ("AcmeCo guard", Phase::Archived, "\u{2713} AcmeCo guard"),
            ("  a\nb\t\tc  ", Phase::Active, "a b c"),
            ("\n\n", Phase::Active, "Untitled"),
            ("fix Bearer abcdef0123456789abcdef now", Phase::Active, "fix Bearer [redacted] now"),
        ];
        for (raw, phase, want) in cases {
            assert_eq!(Title::new(raw, phase).as_str(), want, "{raw:?}");
        }
        assert_eq!(Title::new(&long, Phase::Active).as_str().chars().count(), TITLE_UNITS);
        let done = Title::new(&long, Phase::Done);
        assert!(done.as_str().starts_with(DONE_PREFIX));
        assert_eq!(done.as_str().chars().count(), TITLE_UNITS);
    }

    #[test]
    fn a_token_cut_by_the_title_limit_never_shows_any_body() {
        let token = alloc::format!("{}{}", concat!("gh", "p_"), "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6");
        let whole = alloc::format!("{} {token}", "f".repeat(60));
        for keep in [66_usize, 68, 70, 72, 80] {
            let stored: String = whole.chars().take(keep).collect();
            let shown = Title::new(&stored, Phase::Active);
            assert!(!shown.as_str().contains("ghp") && !shown.as_str().contains("aB3"), "{keep}: {:?}", shown.as_str());
            assert!(shown.as_str().starts_with(&"f".repeat(60)));
        }
        let kept = Title::new("fix ghp_ab and more words", Phase::Active);
        assert_eq!(kept.as_str(), "fix ghp_ab and more words");
    }

    #[test]
    fn the_cut_is_on_a_character_boundary() {
        let wide = "\u{1F600}".repeat(200);
        let t = Title::new(&wide, Phase::Active);
        assert_eq!(t.as_str().chars().count(), TITLE_UNITS / 2);
        assert_eq!(crate::channel::utf16_len(t.as_str()), TITLE_UNITS);
    }

    #[test]
    fn an_emoji_that_straddles_the_limit_is_dropped_whole() {
        let odd = alloc::format!("{}{}", "a".repeat(127), "\u{1F600}");
        let t = Title::new(&odd, Phase::Active);
        assert_eq!(t.as_str(), "a".repeat(127));
        let exact = alloc::format!("{}{}", "a".repeat(126), "\u{1F600}");
        assert_eq!(crate::channel::utf16_len(Title::new(&exact, Phase::Active).as_str()), TITLE_UNITS);
    }

    #[test]
    fn a_deleted_title_has_the_wastebasket_and_is_redacted() {
        assert_eq!(Title::deleted("fix it").as_str(), "\u{1F5D1} fix it");
        let t = Title::deleted("fix Bearer abcdef0123456789abcdef");
        assert_eq!(t.as_str(), "\u{1F5D1} fix Bearer [redacted]");
        assert!(crate::channel::utf16_len(Title::deleted(&"\u{1F600}".repeat(200)).as_str()) <= TITLE_UNITS);
    }
}
