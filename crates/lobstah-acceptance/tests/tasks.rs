//! Stage 2: task lifecycle with a fake `claude` and a private tmux server.
//! Each test skips when `LOBSTAH_BIN` is unset.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_acceptance::{Daemon, Output, Sandbox};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);

macro_rules! with_task {
    ($sb:ident, $d:ident, $t:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        let $sb = common::sandbox(&bin);
        let argv_log = $sb.install_fake_claude().unwrap();
        let $d = common::started(&$sb);
        let $t = create(&$sb, argv_log);
        $body
    }};
}

struct Task {
    id: String,
    runtime_id: String,
    tmux: String,
    argv_log: PathBuf,
}

fn create(sb: &Sandbox, argv_log: PathBuf) -> Task {
    let cwd = sb.root().join("w").join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let s = |k: &str| r[k].as_str().ok_or(format!("missing {k}: {r}")).unwrap().to_owned();
    Task { id: s("task_id"), runtime_id: s("runtime_id"), tmux: s("tmux_session"), argv_log }
}

// no-mut: the polled closure may keep state
fn poll<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < LIMIT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn view(sb: &Sandbox, id: &str) -> Option<Value> {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    r["tasks"].as_array()?.iter().find(|t| t["id"] == id).cloned()
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    view(sb, id).and_then(|v| v[k].as_str().map(str::to_owned)).unwrap_or_default()
}

fn wait_field(sb: &Sandbox, id: &str, k: &str, want: &str) {
    poll(&format!("{k}={want}"), || (field(sb, id, k) == want).then_some(()));
}

fn has_session(sb: &Sandbox, name: &str) -> bool {
    sb.tmux(&["has-session", "-t", name]).unwrap().status == Some(0)
}

fn session_id(t: &Task) -> String {
    let argv =
        poll("the fake claude argv", || std::fs::read_to_string(&t.argv_log).ok().filter(|s| s.contains("\n---\n")));
    let words: Vec<&str> = argv.lines().collect();
    let at = words.iter().position(|w| *w == "--session-id").unwrap();
    words[at + 1].to_owned()
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

fn go_live(sb: &Sandbox, t: &Task) -> String {
    let sid = session_id(t);
    let cwd = sb.root().join("w").join("proj");
    let p = json!({"hook_event_name": "SessionStart", "session_id": sid, "cwd": cwd.to_string_lossy(),
        "transcript_path": "", "source": "startup"});
    hook(sb, t, &p);
    wait_field(sb, &t.id, "runtime", "LIVE");
    sid
}

fn ok(sb: &Sandbox, args: &[&str]) -> Output {
    let o = sb.cli(args).unwrap();
    assert_eq!(o.status, Some(0), "{args:?}: {} {}", o.stdout, o.stderr);
    o
}

#[test]
fn t01_create_lists_one_open_task_with_a_tmux_session() {
    with_task!(sb, _d, t, {
        assert!(!t.id.is_empty() && !t.tmux.is_empty());
        let o = ok(&sb, &["list", "--json"]);
        let v: Value = serde_json::from_str(&o.stdout).unwrap();
        let tasks = v.as_array().unwrap();
        assert_eq!(tasks.len(), 1, "{v}");
        assert_eq!(tasks[0]["id"], t.id.as_str());
        assert_eq!(tasks[0]["lifecycle"], "OPEN");
        assert!(has_session(&sb, &t.tmux), "no tmux session {}", t.tmux);
    });
}

#[test]
fn t02_fake_claude_gets_session_id_and_settings() {
    with_task!(sb, _d, t, {
        let sid = session_id(&t);
        assert_eq!(sid.len(), 36, "{sid}");
        let argv = std::fs::read_to_string(&t.argv_log).unwrap();
        let words: Vec<&str> = argv.lines().collect();
        let at = words.iter().position(|w| *w == "--settings").unwrap();
        let settings = std::path::Path::new(words[at + 1]);
        assert!(settings.starts_with(sb.root().join("c")), "{settings:?}");
        assert!(settings.ends_with("claude-settings.json"));
    });
}

#[test]
fn t03_session_start_makes_the_runtime_live() {
    with_task!(sb, _d, t, {
        assert_eq!(field(&sb, &t.id, "runtime"), "STARTING");
        go_live(&sb, &t);
    });
}

#[test]
fn t04_prompt_then_stop_moves_the_turn() {
    with_task!(sb, _d, t, {
        let sid = go_live(&sb, &t);
        hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": "hi"}));
        wait_field(&sb, &t.id, "turn", "WORKING");
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": sid, "last_assistant_message": "ok"}));
        wait_field(&sb, &t.id, "turn", "WAITING");
    });
}

#[test]
fn t05_rename_changes_the_title() {
    with_task!(sb, _d, t, {
        let o = ok(&sb, &["rename", &t.id, "New title"]);
        assert_eq!(o.stdout, "Renamed: New title\n");
        assert_eq!(field(&sb, &t.id, "title"), "New title");
        let short = field(&sb, &t.id, "short_id");
        ok(&sb, &["rename", &short, "Third title"]);
        assert_eq!(field(&sb, &t.id, "title"), "Third title");
    });
}

#[test]
fn t06_done_marks_the_task_done() {
    with_task!(sb, _d, t, {
        let title = field(&sb, &t.id, "title");
        let o = ok(&sb, &["done", &t.id]);
        assert_eq!(o.stdout, format!("Done: {title}\n  History is kept. `lobstah reopen` continues it.\n"));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
    });
}

#[test]
fn t07_second_done_says_already_done() {
    with_task!(sb, _d, t, {
        let title = field(&sb, &t.id, "title");
        ok(&sb, &["done", &t.id]);
        let o = ok(&sb, &["done", &t.id]);
        assert_eq!(o.stdout, format!("{title} is already done.\n"));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
    });
}

#[test]
fn t08_reopen_makes_the_task_open() {
    with_task!(sb, _d, t, {
        let title = field(&sb, &t.id, "title");
        ok(&sb, &["done", &t.id]);
        let o = ok(&sb, &["reopen", &t.id]);
        assert!(o.stdout.starts_with(&format!("Reopened: {title}\n")), "{}", o.stdout);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    });
}

#[test]
fn t09_archive_then_done_is_refused() {
    with_task!(sb, _d, t, {
        let title = field(&sb, &t.id, "title");
        let o = ok(&sb, &["archive", &t.id]);
        assert!(o.stdout.starts_with(&format!("Archived: {title}\n")), "{}", o.stdout);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "ARCHIVED");
        let o = sb.cli(&["done", &t.id]).unwrap();
        assert_eq!(o.status, Some(1), "{} {}", o.stdout, o.stderr);
        let e = sb.rpc("task.complete", &json!({"selector": t.id})).unwrap_err();
        assert_eq!(e.code, "INVALID_TRANSITION", "{}", e.message);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "ARCHIVED");
    });
}

#[test]
fn t10_delete_needs_confirm_then_removes_task_and_session() {
    with_task!(sb, _d, t, {
        let r = sb.rpc("task.delete", &json!({"selector": t.id})).unwrap();
        assert_eq!(r["needs_confirmation"], true, "{r}");
        assert!(view(&sb, &t.id).is_some());
        assert!(has_session(&sb, &t.tmux));
        sb.rpc("task.delete", &json!({"selector": t.id, "confirm": true})).unwrap();
        let o = ok(&sb, &["list", "--json", "--all"]);
        let v: Value = serde_json::from_str(&o.stdout).unwrap();
        assert!(v.as_array().unwrap().iter().all(|x| x["id"] != t.id.as_str()), "{v}");
        poll("the tmux session to end", || (!has_session(&sb, &t.tmux)).then_some(()));
    });
}

#[test]
fn t11_a_shared_title_word_is_ambiguous() {
    with_task!(sb, _d, t, {
        let second = create(&sb, sb.root().join("claude-argv.log"));
        for (task, title) in [(&t, "alpha one"), (&second, "alpha two")] {
            sb.rpc("task.rename", &json!({"selector": task.id, "title": title})).unwrap();
        }
        let e = sb.rpc("task.get", &json!({"selector": "alpha"})).unwrap_err();
        assert_eq!(e.code, "AMBIGUOUS_TASK", "{}", e.message);
        let o = sb.cli(&["done", "alpha"]).unwrap();
        assert_eq!(o.status, Some(1), "{} {}", o.stdout, o.stderr);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
        assert_eq!(field(&sb, &second.id, "lifecycle"), "OPEN");
    });
}

#[test]
fn t12_restart_keeps_the_task_and_its_session() {
    with_task!(sb, d, t, {
        ok(&sb, &["rename", &t.id, "Kept title"]);
        d.stop().unwrap();
        let _again = Daemon::start(&sb).unwrap();
        assert_eq!(field(&sb, &t.id, "title"), "Kept title");
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
        assert!(has_session(&sb, &t.tmux));
    });
}
