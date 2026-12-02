//! Runtime and turn states, and the rules that Claude hook events apply to them.
//!
//! State names and meanings come from the project specification, sections 17.2 and 17.3.

use core::fmt;

/// What the operating-system process behind a task is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Runtime {
    /// The session exists. `SessionStart` has not arrived yet.
    Starting,
    /// Claude is running.
    Live,
    /// Claude ended cleanly and the task stays open.
    Paused,
    /// The expected runtime vanished without a clean end.
    Interrupted,
    /// No runtime exists, or it was cleaned up after the task finished.
    None,
}

/// What Claude is doing in the current turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Turn {
    /// The task has no first prompt yet.
    New,
    Working,
    Waiting,
    Question,
    Permission,
    Error,
}

impl Runtime {
    /// The wire and storage name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "STARTING",
            Self::Live => "LIVE",
            Self::Paused => "PAUSED",
            Self::Interrupted => "INTERRUPTED",
            Self::None => "NONE",
        }
    }

    /// The state with this name, if any.
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Starting, Self::Live, Self::Paused, Self::Interrupted, Self::None]
            .into_iter()
            .find(|s| s.as_str() == name)
    }
}

impl Turn {
    /// The wire and storage name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "NEW",
            Self::Working => "WORKING",
            Self::Waiting => "WAITING",
            Self::Question => "QUESTION",
            Self::Permission => "PERMISSION",
            Self::Error => "ERROR",
        }
    }

    /// The state with this name, if any.
    pub fn parse(name: &str) -> Option<Self> {
        [Self::New, Self::Working, Self::Waiting, Self::Question, Self::Permission, Self::Error]
            .into_iter()
            .find(|s| s.as_str() == name)
    }
}

impl fmt::Display for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for Turn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The two states a hook event can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct States {
    pub runtime: Runtime,
    pub turn: Turn,
}

/// The kinds of Claude hook event that change state. Any other name is `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookKind {
    SessionStart,
    UserPromptSubmit,
    Stop,
    Other,
}

impl HookKind {
    /// Maps `hook_event_name`. An unknown name is accepted as `Other`.
    pub fn from_name(name: &str) -> Self {
        match name {
            "SessionStart" => Self::SessionStart,
            "UserPromptSubmit" => Self::UserPromptSubmit,
            "Stop" => Self::Stop,
            _ => Self::Other,
        }
    }
}

/// Applies one hook event to the current states.
///
/// Returns the new states, or `None` when the event is ignored. `session_matches` tells whether the
/// event carries the task's own Claude session id.
///
/// - `SessionStart` moves `Starting` to `Live`, only for the task's own session.
/// - `UserPromptSubmit` moves the turn to `Working`, only when the runtime is `Live` and the turn is not already `Working`.
/// - `Stop` moves `Working` to `Waiting`. At any other turn it is ignored.
pub fn apply_hook(kind: HookKind, now: States, session_matches: bool) -> Option<States> {
    match kind {
        HookKind::SessionStart if session_matches && now.runtime == Runtime::Starting => {
            Some(States { runtime: Runtime::Live, ..now })
        }
        HookKind::UserPromptSubmit if now.runtime == Runtime::Live && now.turn != Turn::Working => {
            Some(States { turn: Turn::Working, ..now })
        }
        HookKind::Stop if now.turn == Turn::Working => Some(States { turn: Turn::Waiting, ..now }),
        _ => None,
    }
}

/// Tells whether the turn guard asks for `force`: the turn is `Working` and a runtime exists.
///
/// Without a runtime no hook can end the turn, so the guard has nothing to protect.
pub fn needs_force(now: States) -> bool {
    now.turn == Turn::Working && now.runtime != Runtime::None
}

/// The turn after the session stops. A `Working` turn was cut off and becomes `Waiting`. Any other turn stays.
///
/// The spec gives no value for a cut-off turn. `Waiting` means Claude is not working and the user is next.
pub fn end_turn(turn: Turn) -> Turn {
    if turn == Turn::Working { Turn::Waiting } else { turn }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const RUNTIMES: [Runtime; 5] =
        [Runtime::Starting, Runtime::Live, Runtime::Paused, Runtime::Interrupted, Runtime::None];
    const TURNS: [Turn; 6] = [Turn::New, Turn::Working, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error];

    fn at(runtime: Runtime, turn: Turn) -> States {
        States { runtime, turn }
    }

    #[test]
    fn names_match_the_spec_and_round_trip() {
        let runtimes: Vec<&str> = RUNTIMES.iter().map(|r| r.as_str()).collect();
        assert_eq!(runtimes, ["STARTING", "LIVE", "PAUSED", "INTERRUPTED", "NONE"]);
        let turns: Vec<&str> = TURNS.iter().map(|t| t.as_str()).collect();
        assert_eq!(turns, ["NEW", "WORKING", "WAITING", "QUESTION", "PERMISSION", "ERROR"]);
        assert!(RUNTIMES.iter().all(|r| Runtime::parse(r.as_str()) == Some(*r)));
        assert!(TURNS.iter().all(|t| Turn::parse(t.as_str()) == Some(*t)));
        assert_eq!((Runtime::parse("live"), Turn::parse("")), (None, None));
    }

    #[test]
    fn session_start_makes_a_starting_runtime_live() {
        let got = apply_hook(HookKind::SessionStart, at(Runtime::Starting, Turn::New), true);
        assert_eq!(got, Some(at(Runtime::Live, Turn::New)));
    }

    #[test]
    fn session_start_is_ignored_for_a_foreign_session_or_any_other_runtime() {
        assert_eq!(apply_hook(HookKind::SessionStart, at(Runtime::Starting, Turn::New), false), None);
        for runtime in RUNTIMES.into_iter().filter(|r| *r != Runtime::Starting) {
            assert_eq!(apply_hook(HookKind::SessionStart, at(runtime, Turn::New), true), None, "{runtime}");
        }
    }

    #[test]
    fn a_prompt_needs_a_live_runtime_and_moves_the_turn_to_working() {
        for turn in TURNS.into_iter().filter(|t| *t != Turn::Working) {
            let got = apply_hook(HookKind::UserPromptSubmit, at(Runtime::Live, turn), true);
            assert_eq!(got, Some(at(Runtime::Live, Turn::Working)), "{turn}");
        }
        for runtime in RUNTIMES.into_iter().filter(|r| *r != Runtime::Live) {
            assert_eq!(apply_hook(HookKind::UserPromptSubmit, at(runtime, Turn::New), true), None, "{runtime}");
        }
    }

    #[test]
    fn a_prompt_during_a_working_turn_is_ignored() {
        assert_eq!(apply_hook(HookKind::UserPromptSubmit, at(Runtime::Live, Turn::Working), true), None);
    }

    #[test]
    fn stop_moves_only_a_working_turn_to_waiting() {
        let got = apply_hook(HookKind::Stop, at(Runtime::Live, Turn::Working), true);
        assert_eq!(got, Some(at(Runtime::Live, Turn::Waiting)));
        for turn in TURNS.into_iter().filter(|t| *t != Turn::Working) {
            assert_eq!(apply_hook(HookKind::Stop, at(Runtime::Live, turn), true), None, "{turn}");
        }
    }

    #[test]
    fn the_guard_needs_a_working_turn_and_a_runtime() {
        for runtime in RUNTIMES {
            for turn in TURNS {
                let want = turn == Turn::Working && runtime != Runtime::None;
                assert_eq!(needs_force(at(runtime, turn)), want, "{runtime} {turn}");
            }
        }
    }

    #[test]
    fn a_stopped_session_turns_a_working_turn_into_waiting_and_keeps_the_rest() {
        assert_eq!(end_turn(Turn::Working), Turn::Waiting);
        for turn in TURNS.into_iter().filter(|t| *t != Turn::Working) {
            assert_eq!(end_turn(turn), turn, "{turn}");
        }
    }

    #[test]
    fn an_unknown_event_name_is_other_and_changes_nothing() {
        assert_eq!(HookKind::from_name("SessionStart"), HookKind::SessionStart);
        assert_eq!(HookKind::from_name("UserPromptSubmit"), HookKind::UserPromptSubmit);
        assert_eq!(HookKind::from_name("Stop"), HookKind::Stop);
        for name in ["PreToolUse", "", "stop"] {
            assert_eq!(HookKind::from_name(name), HookKind::Other, "{name}");
        }
        assert_eq!(apply_hook(HookKind::Other, at(Runtime::Live, Turn::Working), true), None);
    }
}
