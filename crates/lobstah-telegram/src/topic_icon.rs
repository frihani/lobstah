//! The Telegram topic icon rules: the sticker lookup and the sweep pacing. Pure.

use lobstah_core::channel::icon::Icon;

/// The time between two icon passes. One topic gets at most one icon edit per pass.
pub const PERIOD_MS: i64 = 3_000;
/// The most icon edits one tick makes.
pub const BATCH_MAX: usize = 1;
/// The most topic rows one pass reads. Only topics that are open and out of date count.
pub const ROWS_MAX: usize = 50;
/// The wait after a failed sticker list call before the next try. A good list stays for the life of the daemon.
pub const FETCH_RETRY_MS: i64 = 300_000;

/// The emoji to look up in the sticker list. Empty means Telegram's default icon (Go `topicIconEmoji`).
#[must_use]
pub const fn emoji(icon: Icon) -> &'static str {
    match icon {
        Icon::Default => "",
        Icon::Working => "\u{26A1}\u{FE0F}",
        Icon::NeedsYou => "\u{2757}\u{FE0F}",
        Icon::Error => "\u{203C}\u{FE0F}",
        Icon::Done => "\u{1F4BC}",
        Icon::Star => "\u{2B50}\u{FE0F}",
    }
}

/// The custom emoji id of `icon` in a sticker list of (emoji, id) pairs. `None` when the list lacks the emoji.
#[must_use]
pub fn find_id<'a>(list: &[(&str, &'a str)], icon: Icon) -> Option<&'a str> {
    list.iter().find(|(e, _)| *e == emoji(icon)).map(|(_, id)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_without_the_emoji_gives_none() {
        let list = [("\u{26A1}\u{FE0F}", "w1"), ("\u{1F4BC}", "d1")];
        assert_eq!(find_id(&list, Icon::Working), Some("w1"));
        assert_eq!(find_id(&list, Icon::Done), Some("d1"));
        assert_eq!(find_id(&list, Icon::Error), None);
        assert_eq!(find_id(&[], Icon::Working), None);
        assert_eq!(find_id(&list, Icon::Star), None, "no star sticker: the caller leaves the icon alone");
        assert_eq!(find_id(&[("\u{2B50}\u{FE0F}", "s1")], Icon::Star), Some("s1"));
    }

    #[test]
    fn the_emoji_are_distinct() {
        let all = [Icon::Default, Icon::Working, Icon::NeedsYou, Icon::Error, Icon::Done, Icon::Star];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(emoji(*a), emoji(*b));
            }
        }
        assert_eq!(emoji(Icon::Default), "");
    }
}
