//! The `MessageDisplay` hook event: flushes of one displayed assistant message, mirrored when the message is whole.
//!
//! The assembly and the hand-over are in `lobstah_chat::mirror`. This file reads the hook JSON.
//! A `Stop` or `UserPromptSubmit` of a session drops the open messages of that session.

use lobstah_chat::mirror::{Flush, Mirror};
use lobstah_core::ids::{RuntimeId, TaskId};
use lobstah_tasks::{AppError, Tasks};
use serde_json::Value;

static MIRROR: Mirror = Mirror::new();

/// The event name this module handles.
pub const EVENT: &str = "MessageDisplay";

/// A flush of a sub-agent is not a task-level message. Only the main session is mirrored.
fn is_subagent(event: &Value) -> bool {
    event.get("agent_id").and_then(Value::as_str).is_some_and(|a| !a.is_empty())
}

/// Drops the open messages of the session when its main agent ends or starts a turn.
fn turn_edge(event: &Value) {
    let name = event.get("hook_event_name").and_then(Value::as_str);
    let session = event.get("session_id").and_then(Value::as_str);
    if let (Some("Stop" | "UserPromptSubmit"), Some(session), false) = (name, session, is_subagent(event)) {
        MIRROR.turn_edge(session);
    }
}

/// Takes one `MessageDisplay` event. Returns false for any other event, which the caller handles.
///
/// # Errors
///
/// Fails with the error of the task use case, such as no matching task.
pub fn handle(tasks: &Tasks, ids: (Option<&TaskId>, Option<&RuntimeId>), event: &Value) -> Result<bool, AppError> {
    if event.get("hook_event_name").and_then(Value::as_str) != Some(EVENT) {
        turn_edge(event);
        return Ok(false);
    }
    if is_subagent(event) {
        return Ok(true);
    }
    let text = |k: &str| event.get(k).and_then(Value::as_str).unwrap_or_default();
    let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
    let last = event.get("final").and_then(Value::as_bool).unwrap_or(false);
    let flush = Flush { session: text("session_id"), message: text("message_id"), index, last, delta: text("delta") };
    MIRROR.flush(tasks, ids, &flush)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use lobstah_chat::mirror::Shown;
    use lobstah_core::ids::ClaudeSessionId;
    use serde_json::json;

    use super::*;

    struct Rec(Mutex<Vec<String>>);

    impl Shown for Rec {
        fn shown(
            &self,
            _: (Option<&TaskId>, Option<&RuntimeId>),
            _: Option<&ClaudeSessionId>,
            text: &str,
            _: &str,
        ) -> Result<(), AppError> {
            self.0.lock().unwrap().push(text.to_owned());
            Ok(())
        }
    }

    fn push(rec: &Rec, s: &str, i: u64, f: bool) -> Option<String> {
        let before = rec.0.lock().unwrap().len();
        let flush = Flush { session: s, message: "m", index: i, last: f, delta: "x" };
        MIRROR.flush(rec, (None, None), &flush).unwrap();
        rec.0.lock().unwrap().get(before).cloned()
    }

    #[test]
    fn a_stop_or_a_prompt_of_a_session_drops_its_open_messages() {
        let rec = Rec(Mutex::new(Vec::new()));
        push(&rec, "sa", 0, false);
        push(&rec, "sb", 0, false);
        turn_edge(&json!({"hook_event_name": "Stop", "session_id": "sa"}));
        assert_eq!(push(&rec, "sa", 1, true), None);
        turn_edge(&json!({"hook_event_name": "UserPromptSubmit", "session_id": "sb", "agent_id": "a"}));
        assert_eq!(push(&rec, "sb", 1, true), Some("xx".into()));
    }

    #[test]
    fn another_event_is_left_to_the_caller_and_a_sub_agent_flush_is_taken_and_dropped() {
        assert!(is_subagent(&json!({"agent_id": "a1"})));
        assert!(!is_subagent(&json!({"agent_id": ""})));
        assert!(!is_subagent(&json!({"hook_event_name": "Stop"})));
    }
}
