//! The related-work block in the `hook.event` reply.

use super::*;
use crate::hook_pointers::tests::{ROOT, search_over};

fn prompt_hook(s: &State, task: &Value, text: &str) -> Value {
    let event = json!({"hook_event_name": "UserPromptSubmit", "session_id": task["claude_session_id"], "prompt": text});
    let r = ask(s, "hook.event", &json!({"task_id": task["id"], "runtime_id": "", "event": event}));
    r.result.unwrap()
}

fn facts(dir: &Path) -> StartFacts {
    let cfg = dir.join("cfg");
    std::fs::create_dir_all(&cfg).unwrap();
    StartFacts::capture(&cfg, |_| None)
}

const DOCS: [(&str, &str); 13] = [
    ("f1", "alpha"),
    ("f2", "beta"),
    ("f3", "gamma"),
    ("f4", "delta"),
    ("f5", "epsilon"),
    ("f6", "zeta"),
    ("f7", "eta"),
    ("f8", "theta"),
    ("f9", "iota"),
    ("f10", "kappa"),
    ("f11", "lambda"),
    ("f12", "sigma"),
    ("reminders", "one-shot reminder flag design"),
];

#[test]
fn a_later_prompt_reply_carries_the_block_only_with_search_and_start_facts() {
    let dir = TestDir::new();
    let s = state_with(&["one"]).with_start_facts(facts(&dir.0)).with_search(search_over(&dir.0, &DOCS));
    let task = task_of(&s, "one");
    let reply = prompt_hook(&s, &task, "fix the one-shot reminder flag");
    let out = &reply["output"]["hookSpecificOutput"];
    let text = out["additionalContext"].as_str().unwrap_or_default();
    assert!(text.starts_with("## Earlier work that matches this"), "{reply}");
    assert!(text.ends_with(&format!("- reminders\n  {ROOT}/reminders/notes.md")), "{reply}");
    assert!(out.get("sessionTitle").is_none(), "{reply}");
    let plain = state_with(&["one"]);
    let task = task_of(&plain, "one");
    assert_eq!(prompt_hook(&plain, &task, "fix the one-shot reminder flag"), json!({"output": {}}));
}
