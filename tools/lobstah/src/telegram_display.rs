//! The `MessageDisplay` hook event: flushes of one displayed assistant message, mirrored when the message is whole.
//!
//! The open messages live in memory. A daemon restart drops them, and the `Stop` text then covers the last one.
//! A `Stop` or `UserPromptSubmit` of a session drops the open messages of that session.

use std::sync::{Mutex, PoisonError};

use lobstah_core::ids::{ClaudeSessionId, RuntimeId, TaskId};
use lobstah_core::telegram::display::{Assembler, display_key};
use lobstah_tasks::{AppError, Tasks};
use serde_json::Value;

static OPEN: Mutex<Assembler> = Mutex::new(Assembler::new());

/// Longest session id or message id kept, in bytes. The assembler key is at most 257 bytes.
const MAX_ID_BYTES: usize = 128;

/// An id is usable when it is not empty, fits `MAX_ID_BYTES` and holds no NUL, the key separator.
fn usable_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES && !id.contains('\0')
}

/// The event name this module handles.
pub const EVENT: &str = "MessageDisplay";

/// A flush of a sub-agent is not a task-level message. Only the main session is mirrored.
fn is_subagent(event: &Value) -> bool {
    event.get("agent_id").and_then(Value::as_str).is_some_and(|a| !a.is_empty())
}

/// Drops the open messages of the session when its main agent ends or starts a turn.
fn turn_edge(event: &Value) {
    let name = event.get("hook_event_name").and_then(Value::as_str);
    let session = event.get("session_id").and_then(Value::as_str).filter(|s| usable_id(s));
    if let (Some("Stop" | "UserPromptSubmit"), Some(session), false) = (name, session, is_subagent(event)) {
        OPEN.lock().unwrap_or_else(PoisonError::into_inner).forget_prefix(&format!("{session}\0"));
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
    if !usable_id(text("session_id")) || !usable_id(text("message_id")) {
        return Ok(true);
    }
    let session = ClaudeSessionId::parse(text("session_id")).ok();
    let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
    let last = event.get("final").and_then(Value::as_bool).unwrap_or(false);
    let message = format!("{}\0{}", text("session_id"), text("message_id"));
    let whole = OPEN.lock().unwrap_or_else(PoisonError::into_inner).push(&message, index, last, text("delta"));
    if let Some(whole) = whole {
        let key = display_key(ids.0.map_or("", TaskId::as_str), &message);
        let whole = lobstah_core::bang::bounded_reply(&whole);
        tasks.message_displayed(ids, session.as_ref(), whole, &key)?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stop_or_a_prompt_of_a_session_drops_its_open_messages() {
        let push = |s: &str, i: u64, f: bool| {
            OPEN.lock().unwrap_or_else(PoisonError::into_inner).push(&format!("{s}\0m"), i, f, "x")
        };
        push("sa", 0, false);
        push("sb", 0, false);
        turn_edge(&json!({"hook_event_name": "Stop", "session_id": "sa"}));
        assert_eq!(push("sa", 1, true), None);
        turn_edge(&json!({"hook_event_name": "UserPromptSubmit", "session_id": "sb", "agent_id": "a"}));
        assert_eq!(push("sb", 1, true), Some("xx".into()));
    }

    #[test]
    fn another_event_is_left_to_the_caller_and_a_sub_agent_flush_is_taken_and_dropped() {
        assert!(is_subagent(&json!({"agent_id": "a1"})));
        assert!(!is_subagent(&json!({"agent_id": ""})));
        assert!(!is_subagent(&json!({"hook_event_name": "Stop"})));
    }

    fn flush(session: &str, message: &str) -> bool {
        let key = format!("{session}\0{message}");
        OPEN.lock().unwrap_or_else(PoisonError::into_inner).push(&key, 0, true, "x").is_some()
    }

    #[test]
    fn an_over_long_session_id_is_ignored() {
        let long = "s".repeat(MAX_ID_BYTES + 1);
        assert!(!usable_id(&long));
        let event = json!({"hook_event_name": "Stop", "session_id": long});
        let key = format!("{long}\0m");
        OPEN.lock().unwrap_or_else(PoisonError::into_inner).push(&key, 0, false, "x");
        turn_edge(&event);
        let again = OPEN.lock().unwrap_or_else(PoisonError::into_inner).push(&key, 1, true, "y");
        assert_eq!(again, Some("xy".into()));
    }

    #[test]
    fn an_over_long_message_id_is_ignored() {
        assert!(!usable_id(&"m".repeat(MAX_ID_BYTES + 1)));
        assert!(!usable_id(""));
    }

    #[test]
    fn an_id_with_nul_is_ignored() {
        assert!(!usable_id("a\0b"));
        assert!(!usable_id("\0"));
    }

    #[test]
    fn an_id_of_exactly_128_bytes_is_accepted() {
        let id = "i".repeat(MAX_ID_BYTES);
        assert!(usable_id(&id));
        assert!(flush(&id, &id));
    }
}
