//! The `PermissionRequest` hook: ask the daemon for a Telegram card, then poll until it is answered (SPEC 27).
//!
//! Contract with Claude Code, from the Go original `internal/interaction/interaction.go`: a decision is printed as
//! `{"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"|"deny"}}}`. An allow
//! carries no `updatedPermissions`, so it is allow once. No output means no decision, and Claude asks in the terminal.
//! The wait is a loop of short calls, so the daemon never holds a request open and no lock is held.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use lobstah_claude::hooks::{self, HookEnv};
use serde_json::{Value, json};

/// The pause between two outcome calls.
pub const POLL: Duration = Duration::from_millis(500);
#[path = "hook_plan.rs"]
mod plan;
#[path = "hook_question.rs"]
mod question;
#[path = "hook_start.rs"]
pub(crate) mod start;

/// Bound of one call to the daemon.
pub(crate) const CALL: Duration = Duration::from_secs(5);
/// Most characters of the command line or path sent to the daemon.
const DETAIL_MAX: usize = 2000;
/// The fixed reason of a deny.
pub const DENY_MESSAGE: &str = "Denied from Telegram.";

/// The decision that allows this one request. It has no permission update, no rule and no mode.
#[must_use]
pub fn allow_json() -> Value {
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow"}}})
}

/// The decision that denies this one request.
#[must_use]
pub fn deny_json() -> Value {
    let decision = json!({"behavior": "deny", "message": DENY_MESSAGE});
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}})
}

/// The one line the card may show: the command of a shell tool, else the path of a file tool. Never the other input.
#[must_use]
pub fn detail_of(event: &Value) -> String {
    let input = event.get("tool_input");
    let field = |key: &str| input.and_then(|i| i.get(key)).and_then(Value::as_str);
    let text = field("command").or_else(|| field("file_path")).or_else(|| field("path")).unwrap_or_default();
    text.chars().take(DETAIL_MAX).collect()
}

fn text_of<'a>(event: &'a Value, key: &str) -> &'a str {
    event.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Asks for a card and waits. `None` means no decision.
fn decide(socket: &Path, env: &HookEnv, event: &Value, pause: Duration) -> Option<Option<Value>> {
    let params = json!({
        "task_id": env.task_id,
        "runtime_id": env.runtime_id,
        "session_id": text_of(event, "session_id"),
        "tool_name": text_of(event, "tool_name"),
        "detail": detail_of(event),
    });
    let opened = hooks::call_value(socket.to_path_buf(), "interaction.open", params, CALL).ok()?;
    let outcome = wait_outcome(socket, &opened, pause);
    match outcome.as_ref().and_then(|v| v.get("state")).and_then(Value::as_str) {
        Some("allow") => Some(Some(allow_json())),
        Some("deny") => Some(Some(deny_json())),
        _ => Some(None),
    }
}

/// Polls the opened interaction until it leaves `pending` or the wait ends. Returns the last outcome object.
/// `None` means no id, a failed call or a wait that ran out.
pub(crate) fn wait_outcome(socket: &Path, opened: &Value, pause: Duration) -> Option<Value> {
    let id = opened.get("id").and_then(Value::as_i64)?;
    let wait = opened.get("wait_ms").and_then(Value::as_u64).unwrap_or(0);
    let deadline = Instant::now().checked_add(Duration::from_millis(wait));
    while deadline.is_some_and(|d| Instant::now() < d) {
        thread::sleep(pause);
        let asked = json!({"id": id});
        let state = hooks::call_value(socket.to_path_buf(), "interaction.outcome", asked, CALL).ok()?;
        if state.get("state").and_then(Value::as_str) != Some("pending") {
            return Some(state);
        }
    }
    None
}

/// The body of `lobstah hook`. Always exits 0. It prints a decision only for a won card.
pub fn run(
    env: &HookEnv,
    fallback: impl FnOnce() -> Option<PathBuf>,
    stdin: &mut impl Read,
    out: &mut impl Write,
) -> ExitCode {
    run_with(env, fallback, stdin, out, POLL)
}

pub(crate) fn run_with(
    env: &HookEnv,
    fallback: impl FnOnce() -> Option<PathBuf>,
    stdin: &mut impl Read,
    out: &mut impl Write,
    pause: Duration,
) -> ExitCode {
    let Ok(event) = hooks::read_event(stdin) else { return ExitCode::SUCCESS };
    let Ok(socket) = hooks::socket_for(env, fallback) else { return ExitCode::SUCCESS };
    // The event always goes first, as at the base. It stamps activity and never changes the turn.
    if let Ok(Some(output)) = hooks::send_event_output(&socket, env, &event, hooks::HOOK_TIMEOUT) {
        let _ = writeln!(out, "{output}");
    }
    let asks = text_of(&event, "hook_event_name") == "PermissionRequest" && !plan::is_plan(&event);
    if let Some(Some(decision)) = asks.then(|| decide(&socket, env, &event, pause)).flatten() {
        let _ = writeln!(out, "{decision}");
    }
    if let Some(approval) = plan::answer(&socket, env, &event, pause) {
        let _ = writeln!(out, "{approval}");
    }
    if let Some(answer) = question::answer(&socket, env, &event, pause) {
        let _ = writeln!(out, "{answer}");
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allow_json_has_no_update_rule_or_mode() {
        let text = allow_json().to_string();
        assert_eq!(
            text,
            r#"{"hookSpecificOutput":{"decision":{"behavior":"allow"},"hookEventName":"PermissionRequest"}}"#
        );
        for banned in ["updatedPermissions", "setMode", "addRules", "bypass", "always"] {
            assert!(!text.contains(banned) && !deny_json().to_string().contains(banned), "{banned}");
        }
    }

    #[test]
    fn the_deny_json_has_a_fixed_message() {
        let d = deny_json();
        assert_eq!(d["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(d["hookSpecificOutput"]["decision"]["message"], DENY_MESSAGE);
    }

    #[test]
    fn only_the_command_or_path_is_taken_from_the_tool_input() {
        let bash = json!({"tool_input": {"command": "ls -la", "description": "secret plan"}});
        assert_eq!(detail_of(&bash), "ls -la");
        let write = json!({"tool_input": {"file_path": "/w/a.txt", "content": "file body"}});
        assert_eq!(detail_of(&write), "/w/a.txt");
        assert_eq!(detail_of(&json!({"tool_input": {"content": "x"}})), "");
        let long = json!({"tool_input": {"command": "é".repeat(5000)}});
        assert_eq!(detail_of(&long).chars().count(), DETAIL_MAX);
    }

    /// A fake daemon: answers two calls in order (`None` drops the call) and returns the methods it saw.
    fn fake_daemon(name: &str, answers: [Option<Value>; 2]) -> (PathBuf, thread::JoinHandle<Vec<String>>) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/hook-permission-unit");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.sock"));
        let _ = std::fs::remove_file(&path);
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let handle = thread::spawn(move || {
            answers
                .into_iter()
                .map(|answer| {
                    let (stream, _) = listener.accept().unwrap();
                    let mut line = String::new(); // no-mut: read_line fills the buffer
                    std::io::BufRead::read_line(&mut std::io::BufReader::new(&stream), &mut line).unwrap();
                    let request: Value = serde_json::from_str(&line).unwrap();
                    if let Some(result) = answer {
                        let reply = json!({"v": 1, "id": "1", "result": result});
                        let _ = (&stream).write_all(format!("{reply}\n").as_bytes());
                    }
                    request["method"].as_str().unwrap().to_owned()
                })
                .collect()
        });
        (path, handle)
    }

    fn run_permission(path: &Path) -> String {
        let env = HookEnv { socket: Some(path.to_path_buf()), task_id: "t".into(), runtime_id: "r".into(), exe: None };
        let event = json!({"hook_event_name": "PermissionRequest", "session_id": "s", "tool_name": "Bash"});
        let mut stdin = std::io::Cursor::new(event.to_string().into_bytes()); // no-mut: Read needs &mut
        let mut out = Vec::new(); // no-mut: the hook writes into it
        let _ = run_with(&env, || None, &mut stdin, &mut out, Duration::from_millis(1));
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn the_event_goes_first_then_the_open_call_and_no_id_prints_nothing() {
        let (path, daemon) = fake_daemon("ok", [Some(json!({})), Some(json!({"id": null}))]);
        assert_eq!(run_permission(&path), "");
        assert_eq!(daemon.join().unwrap(), ["hook.event", "interaction.open"]);
    }

    #[test]
    fn a_failed_event_call_still_asks_and_prints_no_decision() {
        let (path, daemon) = fake_daemon("fail", [None, Some(json!({"id": null}))]);
        assert_eq!(run_permission(&path), "");
        assert_eq!(daemon.join().unwrap(), ["hook.event", "interaction.open"]);
    }
}
