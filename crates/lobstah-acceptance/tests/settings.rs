//! Stage 3: the Claude settings file, the hook command in it, and the session wrapper.
//! Each test skips when `LOBSTAH_BIN` is unset.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_acceptance::{Daemon, ExitingFake, Sandbox};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);
const EVENTS: [&str; 10] = [
    "MessageDisplay",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "PreToolUse",
    "SessionEnd",
    "SessionStart",
    "Stop",
    "StopFailure",
    "UserPromptSubmit",
];

struct Task {
    id: String,
    runtime_id: String,
    tmux: String,
}

fn create(sb: &Sandbox) -> Task {
    let cwd = sb.root().join("w").join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let s = |k: &str| r[k].as_str().ok_or(format!("missing {k}: {r}")).unwrap().to_owned();
    Task { id: s("task_id"), runtime_id: s("runtime_id"), tmux: s("tmux_session") }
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

fn view(sb: &Sandbox, id: &str) -> Value {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    r["tasks"].as_array().unwrap().iter().find(|t| t["id"] == id).cloned().unwrap()
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    view(sb, id)[k].as_str().unwrap_or_default().to_owned()
}

fn wait_field(sb: &Sandbox, id: &str, k: &str, want: &str) {
    poll(&format!("{k}={want}"), || (field(sb, id, k) == want).then_some(()));
}

fn settings_path(sb: &Sandbox) -> PathBuf {
    sb.root().join("c").join("claude-settings.json")
}

fn settings(sb: &Sandbox) -> Value {
    let text = std::fs::read_to_string(settings_path(sb)).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn canon(p: &Path) -> String {
    std::fs::canonicalize(p).unwrap().to_string_lossy().into_owned()
}

fn wait_log(path: &Path) -> String {
    poll("a log file", || std::fs::read_to_string(path).ok().filter(|s| s.contains("---") || s.contains(' ')))
}

fn session_id(argv_log: &Path) -> String {
    let argv =
        poll("the fake claude argv", || std::fs::read_to_string(argv_log).ok().filter(|s| s.contains("\n---\n")));
    let words: Vec<&str> = argv.lines().collect();
    let at = words.iter().position(|w| *w == "--session-id").unwrap();
    words[at + 1].to_owned()
}

fn session_start(sb: &Sandbox, sid: &str) -> Value {
    let cwd = sb.root().join("w").join("proj");
    json!({"hook_event_name": "SessionStart", "session_id": sid, "cwd": cwd.to_string_lossy(),
        "transcript_path": "", "source": "startup"})
}

fn exiting(code: u8) -> Option<(Sandbox, ExitingFake)> {
    let bin = common::bin()?;
    let sb = common::sandbox(&bin);
    let fake = sb.install_exiting_claude(code).unwrap();
    Some((sb, fake))
}

#[test]
fn s01_settings_file_is_written_at_daemon_start() {
    let Some(bin) = common::bin() else { return };
    let sb = common::sandbox(&bin);
    assert!(!settings_path(&sb).exists());
    let _d = common::started(&sb);
    let v = settings(&sb);
    assert!(v["hooks"].is_object(), "{v}");
    let mode = std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(settings_path(&sb)).unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn s02_settings_register_every_event_with_the_binary() {
    let Some(bin) = common::bin() else { return };
    let sb = common::sandbox(&bin);
    let _d = common::started(&sb);
    let v = settings(&sb);
    let hooks = v["hooks"].as_object().unwrap();
    let mut names: Vec<&str> = hooks.keys().map(String::as_str).collect(); // no-mut: sort
    names.sort_unstable();
    assert_eq!(names, EVENTS);
    assert_eq!(v.as_object().unwrap().len(), 1, "only hooks at top level: {v}");
    let me = canon(&bin);
    for (event, groups) in hooks {
        for group in groups.as_array().unwrap() {
            for h in group["hooks"].as_array().unwrap() {
                assert_eq!(h["type"], "command", "{event}");
                assert_eq!(h["command"], me.as_str(), "{event}");
                assert_eq!(h["args"], json!(["hook"]), "{event}");
            }
        }
    }
    let start = hooks["SessionStart"].as_array().unwrap();
    assert_eq!(start.len(), 1);
    assert!(start[0].get("matcher").is_none(), "{}", start[0]);
    assert_eq!(start[0]["hooks"], json!([{"type": "command", "command": me, "args": ["hook"], "timeout": 10}]));
    let pre = hooks["PreToolUse"].as_array().unwrap();
    assert_eq!(pre.len(), 2);
    assert_eq!(pre[0]["matcher"], "AskUserQuestion");
    assert_eq!(pre[0]["hooks"][0]["timeout"], 28800);
    assert_eq!(pre[1]["matcher"], "Bash|PowerShell|Write|Edit|NotebookEdit");
    assert_eq!(pre[1]["hooks"][0]["timeout"], 10);
    assert_eq!(hooks["SessionEnd"][0]["hooks"][0]["timeout"], 1);
    assert_eq!(hooks["MessageDisplay"][0]["hooks"][0]["timeout"], 5);
}

#[test]
fn s03_registered_command_reaches_the_daemon() {
    let Some(bin) = common::bin() else { return };
    let sb = common::sandbox(&bin);
    let argv_log = sb.install_fake_claude().unwrap();
    let _d = common::started(&sb);
    let t = create(&sb);
    let v = settings(&sb);
    let h = &v["hooks"]["SessionStart"][0]["hooks"][0];
    assert_eq!(h["command"], canon(&bin).as_str());
    assert_eq!(h["args"], json!(["hook"]));
    assert_eq!(field(&sb, &t.id, "runtime"), "STARTING");
    let sid = session_id(&argv_log);
    assert_eq!(sb.hook(&t.id, &t.runtime_id, &session_start(&sb, &sid)).unwrap(), Some(0));
    wait_field(&sb, &t.id, "runtime", "LIVE");
}

#[test]
fn s04_session_runs_the_wrapper_not_claude() {
    let Some((sb, fake)) = exiting(0) else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    let argv =
        poll("the fake claude argv", || std::fs::read_to_string(&fake.argv_log).ok().filter(|s| s.contains("\n---\n")));
    assert!(argv.lines().any(|l| l == "--session-id"), "{argv}");
    assert!(argv.lines().any(|l| l == "--settings"), "{argv}");
    let parent = wait_log(&fake.parent_log);
    let bin = canon(&std::path::PathBuf::from(std::env::var_os("LOBSTAH_BIN").unwrap()));
    assert!(parent.starts_with(&format!("{bin} runtime ")), "{parent}");
    assert!(parent.contains(&format!("--task-id {}", t.id)), "{parent}");
    assert!(parent.contains(&format!("--runtime-id {}", t.runtime_id)), "{parent}");
}

#[test]
fn s05_runtime_is_starting_until_the_first_hook() {
    let Some((sb, fake)) = exiting(0) else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    session_id(&fake.argv_log);
    let v = view(&sb, &t.id);
    assert_eq!(v["runtime"], "STARTING", "{v}");
    assert_eq!(v["lifecycle"], "OPEN");
    assert_eq!(v["tmux_alive"], true);
    assert_eq!(v["tmux_session"], t.tmux.as_str());
    assert!(v.get("pid").is_none() && v.get("started_at").is_none(), "{v}");
}

fn exit_case(code: u8) {
    let Some((sb, fake)) = exiting(code) else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    session_id(&fake.argv_log);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    std::fs::File::create(&fake.marker).unwrap();
    wait_field(&sb, &t.id, "lifecycle", "DONE");
    let v = view(&sb, &t.id);
    assert_eq!(v["runtime"], "NONE", "{v}");
    assert_eq!(v["turn"], "NEW", "{v}");
    assert!(v["completed_at"].is_string(), "{v}");
    // The wrapper ends after its summary, so the session goes away on its own.
    poll("the tmux session to end", || {
        (sb.tmux(&["has-session", "-t", &t.tmux]).unwrap().status != Some(0)).then_some(())
    });
    assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
}

#[test]
fn s06_clean_exit_marks_the_task_done_and_ends_the_session() {
    exit_case(0);
}

#[test]
fn s07_failing_exit_ends_the_session() {
    // owner decision: a failing exit leaves the task open
    if lobstah_acceptance::original() {
        exit_case(7);
        return;
    }
    let Some((sb, fake)) = exiting(7) else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    session_id(&fake.argv_log);
    std::fs::File::create(&fake.marker).unwrap();
    wait_field(&sb, &t.id, "runtime", "NONE");
    let v = view(&sb, &t.id);
    assert_eq!(v["lifecycle"], "OPEN", "{v}");
    assert_ne!(v["turn"], "WORKING", "{v}");
    poll("the tmux session to end", || {
        (sb.tmux(&["has-session", "-t", &t.tmux]).unwrap().status != Some(0)).then_some(())
    });
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
}

#[test]
fn s09_daemon_stop_keeps_the_task_open() {
    let Some((sb, fake)) = exiting(0) else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    session_id(&fake.argv_log);
    sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    poll("the tmux session to end", || {
        (sb.tmux(&["has-session", "-t", &t.tmux]).unwrap().status != Some(0)).then_some(())
    });
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
}

#[test]
fn s08_existing_settings_file_is_replaced() {
    let Some(bin) = common::bin() else { return };
    let sb = common::sandbox(&bin);
    std::fs::write(settings_path(&sb), r#"{"user_key": "keep", "hooks": {}}"#).unwrap();
    let _d = common::started(&sb);
    let v = settings(&sb);
    assert!(v.get("user_key").is_none(), "{v}");
    assert_eq!(v["hooks"].as_object().unwrap().len(), EVENTS.len());
}

#[test]
fn s08b_matching_file_is_left_alone_so_a_user_key_survives_a_restart() {
    let Some(bin) = common::bin() else { return };
    let sb = common::sandbox(&bin);
    let d = common::started(&sb);
    let mut v = settings(&sb); // no-mut: add the user key
    v["user_key"] = json!("keep");
    std::fs::write(settings_path(&sb), v.to_string()).unwrap();
    d.stop().unwrap();
    let _again = Daemon::start(&sb).unwrap();
    assert_eq!(settings(&sb)["user_key"], "keep");
}
