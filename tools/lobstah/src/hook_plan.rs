//! The `ExitPlanMode` answer of the `PermissionRequest` hook (SPEC 27).
//!
//! Contract with Claude Code, from the Go original `internal/interaction/interaction.go`: `ApprovePlan` (lines 197 to
//! 208) builds a `PermissionRequest` output whose `decision` has `behavior: "allow"`, `updatedInput` (the tool's own
//! input, line 202) and `updatedPermissions` with one entry `{type: "setMode", mode: "default", destination:
//! "session"}` (line 204). The plan text is `input["plan"]` (line 267) and the path is `input["planFilePath"]`
//! (line 272). An approve is printed from this process's own stdin input. Every other outcome prints nothing.

use std::path::Path;
use std::time::Duration;

use lobstah_claude::hooks::{self, HookEnv};
use serde_json::{Value, json};

use super::{CALL, text_of, wait_outcome};

/// The tool whose plan this hook may approve.
const TOOL: &str = "ExitPlanMode";
/// The only mode an approve sets: manual approval of edits.
const MODE: &str = "default";
/// The only update type an approve prints.
const UPDATE: &str = "setMode";
/// The only place an approve sets the mode.
const DESTINATION: &str = "session";
/// The fixed reason of a deny: Claude stays in plan mode.
pub(crate) const CHANGE_MESSAGE: &str = "Tell Claude what to change in your next message.";

/// Whether the event is a permission request for the plan tool.
pub(crate) fn is_plan(event: &Value) -> bool {
    text_of(event, "hook_event_name") == "PermissionRequest" && text_of(event, "tool_name") == TOOL
}

/// The decision that approves the plan: the tool's own input is echoed and the session mode is set to `default`.
/// It holds one permission update and no rule. A tool input that is not an object gives `None`.
pub(crate) fn approve_json(tool_input: &Value) -> Option<Value> {
    tool_input.as_object()?;
    let update = json!({"type": UPDATE, "mode": MODE, "destination": DESTINATION});
    let decision = json!({"behavior": "allow", "updatedInput": tool_input, "updatedPermissions": [update]});
    Some(json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}}))
}

/// The decision that denies the plan, so Claude stays in plan mode.
pub(crate) fn keep_json() -> Value {
    let decision = json!({"behavior": "deny", "message": CHANGE_MESSAGE});
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}})
}

/// Asks for a plan card and waits. `Some` only for a tap of the allowlisted user on this hook's own card.
pub(crate) fn answer(socket: &Path, env: &HookEnv, event: &Value, pause: Duration) -> Option<Value> {
    if !is_plan(event) {
        return None;
    }
    let input = event.get("tool_input")?;
    input.as_object()?;
    let field = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let params = json!({
        "task_id": env.task_id,
        "runtime_id": env.runtime_id,
        "session_id": text_of(event, "session_id"),
        "tool_name": TOOL,
        "kind": "plan",
        "plan": field("plan"),
        "plan_path": field("planFilePath"),
    });
    let opened = hooks::call_value(socket.to_path_buf(), "interaction.open", params, CALL).ok()?;
    let outcome = wait_outcome(socket, &opened, pause)?;
    match outcome.get("state").and_then(Value::as_str) {
        Some("allow") => approve_json(input),
        Some("deny") => Some(keep_json()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_approve_json_matches_the_contract_exactly() {
        let input = json!({"plan": "Step one", "planFilePath": "/p/a.md"});
        let got = approve_json(&input).unwrap().to_string();
        let want = concat!(
            r#"{"hookSpecificOutput":{"decision":{"behavior":"allow","updatedInput":{"plan":"Step one","#,
            r#""planFilePath":"/p/a.md"},"updatedPermissions":[{"destination":"session","mode":"default","#,
            r#""type":"setMode"}]},"hookEventName":"PermissionRequest"}}"#
        );
        assert_eq!(got, want);
        assert!(approve_json(&json!("text")).is_none());
        assert!(approve_json(&json!(null)).is_none());
    }

    #[test]
    fn only_one_default_set_mode_update_can_ever_be_printed() {
        for input in [json!({}), json!({"plan": "x"}), json!({"plan": "bypassPermissions acceptEdits addRules"})] {
            let out = approve_json(&input).unwrap();
            let updates = out["hookSpecificOutput"]["decision"]["updatedPermissions"].as_array().unwrap();
            assert_eq!(updates.len(), 1);
            assert_eq!(updates[0], json!({"type": "setMode", "mode": "default", "destination": "session"}));
            assert_eq!(out["hookSpecificOutput"]["decision"]["updatedInput"], input);
        }
        let plain = approve_json(&json!({"plan": "x"})).unwrap().to_string();
        for banned in ["addRules", "bypass", "acceptEdits", "always", "dontAsk"] {
            assert!(!plain.contains(banned), "{banned}");
        }
        assert_eq!(MODE, "default");
        assert_eq!(UPDATE, "setMode");
    }

    #[test]
    fn the_keep_json_is_a_deny_with_a_fixed_message() {
        let want = concat!(
            r#"{"hookSpecificOutput":{"decision":{"behavior":"deny","#,
            r#""message":"Tell Claude what to change in your next message."},"hookEventName":"PermissionRequest"}}"#
        );
        assert_eq!(keep_json().to_string(), want);
        assert!(!keep_json().to_string().contains("updatedPermissions"));
    }

    #[test]
    fn only_a_permission_request_for_the_plan_tool_is_a_plan() {
        let event = |name: &str, tool: &str| json!({"hook_event_name": name, "tool_name": tool});
        assert!(is_plan(&event("PermissionRequest", "ExitPlanMode")));
        assert!(!is_plan(&event("PermissionRequest", "Bash")));
        assert!(!is_plan(&event("PreToolUse", "ExitPlanMode")));
        assert!(!is_plan(&json!({})));
    }
}
