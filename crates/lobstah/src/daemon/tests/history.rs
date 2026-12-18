//! `task.history`: turns, the limit, the truncation flag, selector errors and the pane text.

use super::*;
use lobstah_core::ids::SessionName;
use lobstah_tasks::{Key, LiveSession, PasteError, SessionSpec, Tmux};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A tmux whose session is alive once created and whose pane shows `PANE`.
struct LiveTmux(Arc<AtomicBool>);

const PANE: &str = "$ claude\nworking on it\n";

impl Tmux for LiveTmux {
    fn create_session(&self, _: &SessionSpec) -> Result<(), AppError> {
        self.0.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn has_session(&self, _: &SessionName) -> Result<bool, AppError> {
        Ok(self.0.load(Ordering::SeqCst))
    }

    fn kill_session(&self, _: &SessionName) -> Result<(), AppError> {
        Ok(())
    }

    fn list_sessions(&self) -> Result<Vec<LiveSession>, AppError> {
        Ok(Vec::new())
    }

    fn send_line(&self, _: &SessionName, _: &str) -> Result<(), AppError> {
        Ok(())
    }

    fn paste_text(&self, _: &SessionName, _: &str) -> Result<(), PasteError> {
        Ok(())
    }

    fn send_key(&self, _: &SessionName, _: Key) -> Result<(), AppError> {
        Ok(())
    }

    fn capture_pane(&self, _: &SessionName, _: u32) -> Result<Option<String>, AppError> {
        Ok(Some(PANE.to_owned()))
    }
}

fn live_state() -> (State, Arc<AtomicBool>) {
    let alive = Arc::new(AtomicBool::new(false));
    let config = LaunchConfig {
        exe: "/x/lobstah".to_owned(),
        claude_path: "claude".to_owned(),
        settings_path: "/s.json".to_owned(),
        socket: "/x".to_owned(),
    };
    let tasks = Tasks::new(
        Box::new(MemoryStore::default()),
        Box::new(LiveTmux(Arc::clone(&alive))),
        Box::new(SystemClock),
        Box::new(UuidSource),
        config,
    );
    let s = State::new(tasks, Path::new("/run/x.sock"));
    assert!(ask(&s, "task.create", &json!({"origin": "desktop", "cwd": "/w/one"})).error.is_none());
    (s, alive)
}

fn say(s: &State, task: &Value, prompt: &str, reply: &str) {
    let sid = &task["claude_session_id"];
    let ask_event = json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": prompt});
    assert!(
        ask(s, "hook.event", &json!({"task_id": task["id"], "runtime_id": "", "event": ask_event})).error.is_none()
    );
    if !reply.is_empty() {
        let stop = json!({"hook_event_name": "Stop", "session_id": sid, "last_assistant_message": reply});
        assert!(ask(s, "hook.event", &json!({"task_id": task["id"], "runtime_id": "", "event": stop})).error.is_none());
    }
}

fn history(s: &State, task: &Value, extra: &Value) -> Value {
    let mut params = json!({"selector": task["id"]}); // no-mut: the test adds its keys
    for (k, v) in extra.as_object().into_iter().flatten() {
        params[k] = v.clone();
    }
    let r = ask(s, "task.history", &params);
    assert!(r.error.is_none(), "{r:?}");
    r.result.unwrap()
}

fn texts(h: &Value, key: &str) -> Vec<String> {
    h["turns"].as_array().into_iter().flatten().map(|t| t[key].as_str().unwrap_or_default().to_owned()).collect()
}

#[test]
fn turns_come_oldest_first_with_prompt_and_reply() {
    let s = state_with(&["one"]);
    let task = task_of(&s, "one");
    say(&s, &task, "first", "one done");
    say(&s, &task, "second", "two done");
    let h = history(&s, &task, &json!({}));
    assert_eq!(texts(&h, "prompt"), ["first", "second"]);
    assert_eq!(texts(&h, "reply"), ["one done", "two done"]);
    assert!(h["turns"][0]["started_at"].as_str().is_some_and(|t| t.ends_with('Z')), "{h}");
    assert!(h["turns"][0].get("failed").is_none(), "{h}");
    assert!(h.get("truncated").is_none() && h.get("pane").is_none(), "{h}");
}

#[test]
fn the_limit_keeps_the_newest_and_sets_truncated() {
    let s = state_with(&["one"]);
    let task = task_of(&s, "one");
    for n in 1..=3 {
        say(&s, &task, &format!("p{n}"), &format!("r{n}"));
    }
    let two = history(&s, &task, &json!({"limit": 2}));
    assert_eq!(texts(&two, "prompt"), ["p2", "p3"]);
    assert_eq!(two["truncated"], true);
    let all = history(&s, &task, &json!({"limit": 3}));
    assert_eq!(texts(&all, "prompt"), ["p1", "p2", "p3"]);
    assert!(all.get("truncated").is_none(), "{all}");
}

#[test]
fn a_cut_off_turn_is_failed_and_has_no_reply() {
    let s = state_with(&["one"]);
    let task = task_of(&s, "one");
    say(&s, &task, "lost", "");
    say(&s, &task, "next", "ok");
    let h = history(&s, &task, &json!({}));
    assert_eq!(h["turns"][0]["failed"], true, "{h}");
    assert!(h["turns"][0].get("reply").is_none(), "{h}");
    assert!(h["turns"][1].get("failed").is_none(), "{h}");
}

#[test]
fn an_unknown_selector_fails_like_task_get() {
    let s = state_with(&["one"]);
    let history = ask(&s, "task.history", &json!({"selector": "nope"}));
    let get = ask(&s, "task.get", &json!({"selector": "nope"}));
    assert_eq!(code(&history), Some(ErrorCode::TaskNotFound));
    assert_eq!(history.error, get.error);
    assert_eq!(code(&ask(&s, "task.history", &json!({}))), Some(ErrorCode::InvalidRequest));
}

#[test]
fn no_pane_text_without_a_live_session() {
    let s = state_with(&["one"]);
    let task = task_of(&s, "one");
    let h = history(&s, &task, &json!({"pane": true}));
    assert!(h.get("pane").is_none(), "{h}");
}

#[test]
fn pane_text_comes_only_when_asked_and_alive() {
    let (s, _) = live_state();
    let task = task_of(&s, "one");
    assert_eq!(history(&s, &task, &json!({"pane": true}))["pane"], PANE);
    assert!(history(&s, &task, &json!({})).get("pane").is_none());
}

#[test]
fn a_gone_session_gives_no_pane_even_if_tmux_could_answer() {
    let (s, alive) = live_state();
    let task = task_of(&s, "one");
    alive.store(false, Ordering::SeqCst);
    assert!(history(&s, &task, &json!({"pane": true})).get("pane").is_none());
}
