//! Task lifecycle states and the legal moves between them.
//!
//! The rules come from the project specification, not yet published.
//! The specification says archive "moves the task to ARCHIVED" and names no source
//! state. The original implementation allows `OPEN -> ARCHIVED` and `DONE -> ARCHIVED`, and
//! reopens from `DONE` and `ARCHIVED`. This code follows it.

use core::fmt;

/// Whether a task is open, done or archived.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lifecycle {
    Open,
    Done,
    Archived,
}

/// An explicit user action that can change the lifecycle.
///
/// A crash, a Claude `Stop` or a tmux exit is never an action (spec 17.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    MarkDone,
    Archive,
    Reopen,
}

/// The result of a legal action, so a caller can tell a change from a repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The task moved to this state.
    Changed(Lifecycle),
    /// The task was already in this state. Nothing changed.
    AlreadyThere(Lifecycle),
}

/// An action that is not legal in the current state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IllegalTransition {
    pub from: Lifecycle,
    pub action: Action,
}

impl Lifecycle {
    /// The stored name of the state, as written in the spec.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "OPEN",
            Self::Done => "DONE",
            Self::Archived => "ARCHIVED",
        }
    }
}

impl Lifecycle {
    /// The state with this stored name, if any.
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Open, Self::Done, Self::Archived].into_iter().find(|s| s.as_str() == name)
    }
}

impl Outcome {
    /// The state the task is in after the action.
    pub fn state(self) -> Lifecycle {
        match self {
            Self::Changed(state) | Self::AlreadyThere(state) => state,
        }
    }
}

impl fmt::Display for Lifecycle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for IllegalTransition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot apply {:?} to a task in state {}", self.action, self.from)
    }
}

impl core::error::Error for IllegalTransition {}

/// Applies `action` to a task in state `from`.
///
/// A repeated action succeeds with [`Outcome::AlreadyThere`] (a rule from the project specification).
///
/// # Errors
///
/// Fails with [`IllegalTransition`] when the move is not in the table.
pub fn transition(from: Lifecycle, action: Action) -> Result<Outcome, IllegalTransition> {
    use Outcome::{AlreadyThere, Changed};
    match (from, action) {
        (Lifecycle::Open, Action::MarkDone) => Ok(Changed(Lifecycle::Done)),
        (Lifecycle::Open | Lifecycle::Done, Action::Archive) => Ok(Changed(Lifecycle::Archived)),
        (Lifecycle::Done | Lifecycle::Archived, Action::Reopen) => Ok(Changed(Lifecycle::Open)),
        (Lifecycle::Done, Action::MarkDone)
        | (Lifecycle::Archived, Action::Archive)
        | (Lifecycle::Open, Action::Reopen) => Ok(AlreadyThere(from)),
        (Lifecycle::Archived, Action::MarkDone) => Err(IllegalTransition { from, action }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Action::{Archive, MarkDone, Reopen};
    use Lifecycle::{Archived, Done, Open};
    use Outcome::{AlreadyThere, Changed};
    use std::string::ToString;
    use std::vec::Vec;

    #[test]
    fn legal_moves() {
        let legal = [
            (Open, MarkDone, Done),
            (Open, Archive, Archived),
            (Done, Archive, Archived),
            (Done, Reopen, Open),
            (Archived, Reopen, Open),
        ];
        for (from, action, to) in legal {
            assert_eq!(transition(from, action), Ok(Changed(to)), "{from} {action:?}");
        }
    }

    #[test]
    fn repeated_actions_succeed_without_a_change() {
        let repeats = [(Done, MarkDone), (Archived, Archive), (Open, Reopen)];
        for (from, action) in repeats {
            let outcome = transition(from, action);
            assert_eq!(outcome, Ok(AlreadyThere(from)), "{from} {action:?}");
            assert_eq!(outcome.map(Outcome::state), Ok(from));
        }
    }

    #[test]
    fn illegal_moves() {
        let illegal = [(Archived, MarkDone)];
        for (from, action) in illegal {
            assert_eq!(transition(from, action), Err(IllegalTransition { from, action }), "{from} {action:?}");
        }
    }

    #[test]
    fn every_pair_is_covered() {
        let states = [Open, Done, Archived];
        let actions = [MarkDone, Archive, Reopen];
        let results: Vec<_> = states.iter().flat_map(|s| actions.iter().map(move |a| transition(*s, *a))).collect();
        let changed = results.iter().filter(|r| matches!(r, Ok(Changed(_)))).count();
        let repeated = results.iter().filter(|r| matches!(r, Ok(AlreadyThere(_)))).count();
        let illegal = results.iter().filter(|r| r.is_err()).count();
        assert_eq!((changed, repeated, illegal), (5, 3, 1));
    }

    #[test]
    fn names_match_the_spec() {
        assert_eq!(Open.as_str(), "OPEN");
        assert_eq!(Done.to_string(), "DONE");
        assert_eq!(Archived.as_str(), "ARCHIVED");
    }

    #[test]
    fn error_text_names_state_and_action() {
        let err = IllegalTransition { from: Archived, action: MarkDone };
        assert_eq!(err.to_string(), "cannot apply MarkDone to a task in state ARCHIVED");
    }
}
