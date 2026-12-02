//! Short ids, slugs, tmux session names and selector matching. Pure rules, no IO.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::ids::{IdError, SessionName, ShortId, TaskId};

/// Longest slug in characters.
pub const SLUG_MAX: usize = 48;

/// The first six characters of the id with dashes removed.
pub fn short_id(id: &TaskId) -> ShortId {
    id.short_id()
}

/// The title used when nothing else is left (spec section 20, step 7).
pub fn untitled(short: &str) -> String {
    format!("Untitled task {short}")
}

/// A lowercase dash-joined form of `title`. Only ASCII letters and digits count as word characters.
/// Falls back to the slug of [`untitled`] when nothing is left.
pub fn slug(title: &str, short: &str) -> String {
    let words: Vec<String> = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .collect();
    let cut: String = words.join("-").chars().take(SLUG_MAX).collect();
    let trimmed = cut.trim_matches('-');
    if trimmed.is_empty() { slug(&untitled(short), short) } else { String::from(trimmed) }
}

/// Longest title in characters (spec section 20, step 6).
pub const TITLE_MAX: usize = 72;

/// How many numbered suffixes `unique_slug` tries before it gives up.
const SLUG_TRIES: usize = 1000;

/// Collapses whitespace and caps the title at [`TITLE_MAX`] characters (spec section 20, steps 1, 5, 6).
/// An empty result means the caller uses [`untitled`].
pub fn clean_title(raw: &str) -> String {
    let joined = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = joined.chars().take(TITLE_MAX).collect();
    String::from(cut.trim_end())
}

/// `slug`, or `slug-<short id>` when another task already uses it, then `slug-<short id>-<n>`.
/// The result stays within [`SLUG_MAX`]. After [`SLUG_TRIES`] numbered tries it returns the first suffixed form.
pub fn unique_slug(slug: &str, short: &str, taken: &[&str]) -> String {
    if !taken.contains(&slug) {
        return String::from(slug);
    }
    let with_suffix = |suffix: &str| {
        let room = SLUG_MAX.saturating_sub(suffix.chars().count() + 1);
        let base: String = slug.chars().take(room).collect();
        format!("{}-{suffix}", base.trim_end_matches('-'))
    };
    let first = with_suffix(short);
    if !taken.contains(&first.as_str()) {
        return first;
    }
    (2..=SLUG_TRIES)
        .map(|n| with_suffix(&format!("{short}-{n}")))
        .find(|c| !taken.contains(&c.as_str()))
        .unwrap_or(first)
}

/// The tmux session name for a task.
///
/// # Errors
///
/// Fails with [`IdError::SessionName`] when `slug` has a character that a session name cannot have.
pub fn session_name(short: &ShortId, slug: &str) -> Result<SessionName, IdError> {
    SessionName::parse(&format!("lb-{short}-{slug}"))
}

/// The fields of a task that a selector can match.
#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    pub id: &'a str,
    pub slug: &'a str,
    pub title: &'a str,
}

/// The result of matching a selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    NoMatch,
    /// The index of the one match.
    One(usize),
    Many,
}

/// Matches `selector` in order: exact id, id prefix, exact slug, slug prefix, title substring.
///
/// The first rule that matches anything decides. A tie inside that rule is [`Selection::Many`].
/// Matching ignores case. An id prefix may leave out the dashes.
pub fn select(selector: &str, items: &[Candidate<'_>]) -> Selection {
    let sel = selector.trim().to_lowercase();
    if sel.is_empty() {
        return Selection::NoMatch;
    }
    let rules: [&dyn Fn(&Candidate<'_>) -> bool; 5] = [
        &|c| c.id.to_lowercase() == sel,
        &|c| {
            let id = c.id.to_lowercase();
            id.starts_with(&sel) || id.replace('-', "").starts_with(&sel)
        },
        &|c| c.slug.to_lowercase() == sel,
        &|c| c.slug.to_lowercase().starts_with(&sel),
        &|c| c.title.to_lowercase().contains(&sel),
    ];
    for rule in rules {
        let hits: Vec<usize> = items.iter().enumerate().filter(|(_, c)| rule(c)).map(|(i, _)| i).collect();
        match hits.as_slice() {
            [] => {}
            [one] => return Selection::One(*one),
            _ => return Selection::Many,
        }
    }
    Selection::NoMatch
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0a1b2c3d-1111-4222-8333-444455556666";

    fn c<'a>(id: &'a str, slug: &'a str, title: &'a str) -> Candidate<'a> {
        Candidate { id, slug, title }
    }

    #[test]
    fn short_id_is_six_characters_without_dashes() {
        let id = TaskId::parse(ID).unwrap();
        assert_eq!(short_id(&id).as_str(), "0a1b2c");
    }

    #[test]
    fn slug_joins_words_and_drops_symbols() {
        assert_eq!(slug("Fix the  Login_Bug!", "abcdef"), "fix-the-login-bug");
        assert_eq!(slug("a".repeat(80).as_str(), "abcdef").len(), SLUG_MAX);
    }

    #[test]
    fn empty_slug_falls_back_to_the_untitled_title() {
        assert_eq!(untitled("abcdef"), "Untitled task abcdef");
        assert_eq!(slug("!!! ???", "abcdef"), "untitled-task-abcdef");
    }

    #[test]
    fn non_ascii_letters_are_separators() {
        assert_eq!(slug("Café au lait", "abcdef"), "caf-au-lait");
        assert_eq!(slug("日本語", "abcdef"), "untitled-task-abcdef");
    }

    #[test]
    fn a_taken_slug_gets_the_short_id_within_the_cap() {
        assert_eq!(unique_slug("p", "abcdef", &["x"]), "p");
        assert_eq!(unique_slug("p", "abcdef", &["p"]), "p-abcdef");
        let long = "a".repeat(SLUG_MAX);
        let got = unique_slug(&long, "abcdef", &[long.as_str()]);
        assert_eq!(got.chars().count(), SLUG_MAX);
        assert!(got.ends_with("-abcdef"));
    }

    #[test]
    fn a_suffixed_slug_that_is_also_taken_gets_a_number() {
        assert_eq!(unique_slug("p", "000004", &["p", "p-000004"]), "p-000004-2");
        assert_eq!(unique_slug("p", "000004", &["p", "p-000004", "p-000004-2"]), "p-000004-3");
        let title_slug = slug("p 000004", "000004");
        assert_eq!(title_slug, "p-000004");
        assert_eq!(unique_slug(&title_slug, "000004", &["p-000004"]), "p-000004-000004");
        let long = "a".repeat(SLUG_MAX);
        let first = unique_slug(&long, "abcdef", &[long.as_str()]);
        let second = unique_slug(&long, "abcdef", &[long.as_str(), first.as_str()]);
        assert_ne!(first, second);
        assert!(second.chars().count() <= SLUG_MAX);
    }

    #[test]
    fn exhausted_numbers_fall_back_to_the_first_suffixed_form() {
        let owned: Vec<String> = core::iter::once(String::from("p"))
            .chain(core::iter::once(String::from("p-abcdef")))
            .chain((2..=SLUG_TRIES).map(|n| format!("p-abcdef-{n}")))
            .collect();
        let taken: Vec<&str> = owned.iter().map(String::as_str).collect();
        assert_eq!(unique_slug("p", "abcdef", &taken), "p-abcdef");
    }

    #[test]
    fn a_title_collapses_whitespace_and_caps_at_72_characters() {
        assert_eq!(clean_title("  a \t b\n\n c  "), "a b c");
        assert_eq!(clean_title("   "), "");
        let cut = clean_title(&"é".repeat(100));
        assert_eq!(cut.chars().count(), TITLE_MAX);
        let word = format!("{} tail", "x".repeat(71));
        assert_eq!(clean_title(&word), "x".repeat(71));
    }

    #[test]
    fn session_name_has_the_lb_prefix() {
        let short = ShortId::parse("abcdef").unwrap();
        assert_eq!(session_name(&short, "my-task").unwrap().as_str(), "lb-abcdef-my-task");
        assert_eq!(session_name(&short, "a#b"), Err(IdError::SessionName));
    }

    #[test]
    fn each_rule_matches() {
        let items = [c(ID, "alpha-one", "Big Plan")];
        for sel in [ID, "0a1b2c", "0A1B2C3D1111", "alpha-one", "alpha", "plan", " BIG "] {
            assert_eq!(select(sel, &items), Selection::One(0), "{sel}");
        }
    }

    #[test]
    fn no_match_and_empty_selector() {
        let items = [c(ID, "alpha", "Big Plan")];
        assert_eq!(select("zzz", &items), Selection::NoMatch);
        assert_eq!(select("  ", &items), Selection::NoMatch);
        assert_eq!(select("x", &[]), Selection::NoMatch);
    }

    #[test]
    fn a_shared_rule_is_many() {
        let items = [c("aaaa-1", "one", "Shared word"), c("bbbb-2", "two", "Another shared")];
        assert_eq!(select("shared", &items), Selection::Many);
    }

    #[test]
    fn a_stronger_rule_beats_a_weaker_tie() {
        let items = [c("aaaa-1", "one", "alpha beta"), c("alpha-2", "two", "alpha gamma")];
        assert_eq!(select("alpha", &items), Selection::One(1));
        assert_eq!(select("beta", &items), Selection::One(0));
    }
}
