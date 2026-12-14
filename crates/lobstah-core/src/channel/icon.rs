//! The state marker of a task, shown by a channel as a topic icon (Go `topicIconEmoji`, `resolveTopicIcon`).

use crate::state::Turn;
use crate::task::Lifecycle;

/// What a marker shows. Go has the same five choices: no icon, working, needs you, error and done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Default,
    Working,
    NeedsYou,
    Error,
    Done,
    /// A starred task. It wins over every other icon (Go `resolveTopicIcon`, `topic_icon.go:50`).
    Star,
}

impl Icon {
    /// The stored number. 0 is kept for "not known": set it at the next pass.
    #[must_use]
    pub const fn code(self) -> i64 {
        match self {
            Self::Default => 1,
            Self::Working => 2,
            Self::NeedsYou => 3,
            Self::Error => 4,
            Self::Done => 5,
            Self::Star => 6,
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

/// The icon of a task that may be starred. A star wins over every lifecycle and turn.
#[must_use]
pub const fn icon_for_task(starred: bool, lifecycle: Lifecycle, turn: Turn) -> Icon {
    if starred { Icon::Star } else { icon_for(lifecycle, turn) }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_star_wins_over_every_state() {
        let turns = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];
        for l in [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived] {
            for t in turns {
                assert_eq!(icon_for_task(true, l, t), Icon::Star, "{l:?} {t:?}");
                assert_eq!(icon_for_task(false, l, t), icon_for(l, t), "{l:?} {t:?}");
            }
        }
    }

    #[test]
    fn the_codes_are_distinct() {
        let all = [Icon::Default, Icon::Working, Icon::NeedsYou, Icon::Error, Icon::Done, Icon::Star];
        for (i, a) in all.iter().enumerate() {
            assert_ne!(a.code(), 0);
            for b in &all[i + 1..] {
                assert_ne!(a.code(), b.code());
            }
        }
    }
}
