//! The topic icon of a task (Go `topicIconEmoji`, `resolveTopicIcon`). Pure: `now` is passed in.

use alloc::vec::Vec;

use crate::state::Turn;
use crate::task::Lifecycle;
use crate::telegram::Class;

/// The time between two icon passes. One topic gets at most one icon edit per pass.
pub const PERIOD_MS: i64 = 3_000;
/// The most icon edits one tick makes.
pub const BATCH_MAX: usize = 1;
/// The most topic rows one pass reads. Only topics that are open and out of date count.
pub const ROWS_MAX: usize = 50;
/// The wait after a failed sticker list call before the next try. A good list stays for the life of the daemon.
pub const FETCH_RETRY_MS: i64 = 300_000;

/// What a topic icon shows. Go has the same five choices: no icon, working, needs you, error and done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Default,
    Working,
    NeedsYou,
    Error,
    Done,
}

impl Icon {
    /// The emoji to look up in the sticker list. Empty means Telegram's default icon (Go `topicIconEmoji`).
    #[must_use]
    pub const fn emoji(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Working => "\u{26A1}\u{FE0F}",
            Self::NeedsYou => "\u{2757}\u{FE0F}",
            Self::Error => "\u{203C}\u{FE0F}",
            Self::Done => "\u{1F4BC}",
        }
    }

    /// The stored number. 0 is kept for "not known": set it at the next pass.
    #[must_use]
    pub const fn code(self) -> i64 {
        match self {
            Self::Default => 1,
            Self::Working => 2,
            Self::NeedsYou => 3,
            Self::Error => 4,
            Self::Done => 5,
        }
    }
}

/// The icon of a task. Go ignores the runtime, so does this rule. Done and archived win, then the turn counts.
#[must_use]
pub const fn icon_for(lifecycle: Lifecycle, turn: Turn) -> Icon {
    match lifecycle {
        Lifecycle::Done | Lifecycle::Archived => Icon::Done,
        Lifecycle::Open => match turn {
            Turn::Question | Turn::Permission => Icon::NeedsYou,
            Turn::Error => Icon::Error,
            Turn::Working => Icon::Working,
            Turn::Waiting | Turn::New => Icon::Default,
        },
    }
}

/// The custom emoji id of `icon` in a sticker list of (emoji, id) pairs. `None` when the list lacks the emoji.
#[must_use]
pub fn find_id<'a>(list: &[(&str, &'a str)], icon: Icon) -> Option<&'a str> {
    list.iter().find(|(emoji, _)| *emoji == icon.emoji()).map(|(_, id)| *id)
}

/// True when the sticker list may be fetched: none is held and the wait after the last failure has passed.
#[must_use]
pub const fn fetch_due(held: bool, retry_at: i64, now: i64) -> bool {
    !held && now >= retry_at
}

/// The time of the next try after a failed fetch.
#[must_use]
pub const fn retry_at(now: i64) -> i64 {
    now.saturating_add(FETCH_RETRY_MS)
}

/// What the sweep does after one failed edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The icon is set, or was already set.
    Done,
    /// The edit can never work for this state: record the icon as set and go on.
    Settled,
    /// A 429: stay quiet for `retry_after` seconds.
    Wait(u64),
    /// A transient failure or a rejected token: pause, and start the next pass after this topic.
    Pause,
}

/// The verdict of one failure class. A gone topic and a dropped call are permanent.
#[must_use]
pub const fn verdict(class: Class) -> Verdict {
    match class {
        Class::AlreadyDone => Verdict::Done,
        Class::TopicGone | Class::Drop => Verdict::Settled,
        Class::Retry { after_secs: Some(s) } => Verdict::Wait(s),
        Class::Retry { after_secs: None } | Class::Stop => Verdict::Pause,
    }
}

/// Puts the rows with an id after `last` first, in order, then the rest. `last` is the topic that failed last.
#[must_use]
pub fn rotate_after<T>(rows: Vec<T>, last: &str, id: impl Fn(&T) -> &str) -> Vec<T> {
    let (after, before): (Vec<T>, Vec<T>) = rows.into_iter().partition(|r| id(r) > last);
    after.into_iter().chain(before).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_permanent_class_settles_and_a_transient_one_pauses() {
        assert_eq!(verdict(Class::TopicGone), Verdict::Settled);
        assert_eq!(verdict(Class::Drop), Verdict::Settled);
        assert_eq!(verdict(Class::AlreadyDone), Verdict::Done);
        assert_eq!(verdict(Class::Retry { after_secs: Some(7) }), Verdict::Wait(7));
        assert_eq!(verdict(Class::Retry { after_secs: None }), Verdict::Pause);
        assert_eq!(verdict(Class::Stop), Verdict::Pause);
    }

    #[test]
    fn the_rows_after_the_failed_topic_come_first() {
        let rows = alloc::vec!["a", "b", "c", "d"];
        assert_eq!(rotate_after(rows.clone(), "b", |r| r), ["c", "d", "a", "b"]);
        assert_eq!(rotate_after(rows.clone(), "d", |r| r), ["a", "b", "c", "d"]);
        assert_eq!(rotate_after(rows.clone(), "", |r| r), rows);
        assert_eq!(rotate_after(Vec::<&str>::new(), "b", |r| r), Vec::<&str>::new());
    }

    #[test]
    fn every_state_has_the_go_icon() {
        let turns = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];
        for l in [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived] {
            for t in turns {
                let want = match (l, t) {
                    (Lifecycle::Open, Turn::Question | Turn::Permission) => Icon::NeedsYou,
                    (Lifecycle::Open, Turn::Error) => Icon::Error,
                    (Lifecycle::Open, Turn::Working) => Icon::Working,
                    (Lifecycle::Open, _) => Icon::Default,
                    _ => Icon::Done,
                };
                assert_eq!(icon_for(l, t), want, "{l:?} {t:?}");
            }
        }
    }

    #[test]
    fn emoji_and_codes_are_distinct() {
        let all = [Icon::Default, Icon::Working, Icon::NeedsYou, Icon::Error, Icon::Done];
        for (i, a) in all.iter().enumerate() {
            assert_ne!(a.code(), 0);
            for b in &all[i + 1..] {
                assert_ne!(a.code(), b.code());
                assert_ne!(a.emoji(), b.emoji());
            }
        }
        assert_eq!(Icon::Default.emoji(), "");
    }

    #[test]
    fn a_list_without_the_emoji_gives_none() {
        let list = [("\u{26A1}\u{FE0F}", "w1"), ("\u{1F4BC}", "d1")];
        assert_eq!(find_id(&list, Icon::Working), Some("w1"));
        assert_eq!(find_id(&list, Icon::Done), Some("d1"));
        assert_eq!(find_id(&list, Icon::Error), None);
        assert_eq!(find_id(&[], Icon::Working), None);
    }

    #[test]
    fn the_list_is_fetched_once_and_again_only_after_a_failure_and_the_wait() {
        assert!(fetch_due(false, 0, 10));
        assert!(!fetch_due(true, 0, 10));
        let at = retry_at(1_000);
        assert!(!fetch_due(false, at, at - 1));
        assert!(fetch_due(false, at, at));
        assert_eq!(retry_at(i64::MAX), i64::MAX);
    }
}
