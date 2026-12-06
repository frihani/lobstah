//! Stage 4: resume of a task's Claude session after attach, reopen, a lost session or a daemon restart.
//! Each test skips when `LOBSTAH_BIN` is unset. The attach RPC is the call the CLI makes before it attaches a terminal.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, Sandbox};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);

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

fn has_session(sb: &Sandbox, name: &str) -> bool {
    sb.tmux(&["has-session", "-t", name]).unwrap().status == Some(0)
}

fn wait_gone(sb: &Sandbox, name: &str) {
    poll("the tmux session to end", || (!has_session(sb, name)).then_some(()));
}

fn kill_session(sb: &Sandbox, name: &str) {
    let o = sb.tmux(&["kill-session", "-t", name]).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    wait_gone(sb, name);
}

/// Every launch the fake claude logged, one list of arguments each.
fn launches(log: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    // A block counts only once its closing `---` line is written, so a launch still being logged is not read.
    let blocks: Vec<&str> = text.split("---\n").collect();
    let complete = blocks.len().saturating_sub(1);
    blocks.iter().take(complete).map(|c| c.lines().map(str::to_owned).collect()).collect()
}

fn wait_launches(log: &Path, n: usize) -> Vec<Vec<String>> {
    poll(&format!("{n} launches"), || Some(launches(log)).filter(|l| l.len() >= n))
}

/// Wait a moment, then check that no launch beyond `n` appeared.
fn assert_no_more_launches(log: &Path, n: usize) {
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(launches(log).len(), n, "{:?}", launches(log));
}

fn arg_after<'a>(launch: &'a [String], flag: &str) -> Option<&'a str> {
    let at = launch.iter().position(|w| w == flag)?;
    launch.get(at + 1).map(String::as_str)
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

/// Wait for the first launch, send `SessionStart` and wait for LIVE. Returns the Claude session id.
fn go_live(sb: &Sandbox, t: &Task) -> String {
    let first = wait_launches(&t.argv_log, 1).remove(0);
    let sid = arg_after(&first, "--session-id").unwrap().to_owned();
    let cwd = sb.root().join("w").join("proj");
    let p = json!({"hook_event_name": "SessionStart", "session_id": sid, "cwd": cwd.to_string_lossy(),
        "transcript_path": "", "source": "startup"});
    hook(sb, t, &p);
    wait_field(sb, &t.id, "runtime", "LIVE");
    sid
}

fn attach(sb: &Sandbox, id: &str) -> Value {
    sb.rpc("task.attach", &json!({"selector": id})).unwrap()
}

/// The launch at `index` resumes `sid` and does not create a session.
fn assert_resumes(launches: &[Vec<String>], index: usize, sid: &str) {
    let l = &launches[index];
    assert_eq!(arg_after(l, "--resume"), Some(sid), "{l:?}");
    assert!(!l.iter().any(|w| w == "--session-id"), "{l:?}");
}

fn setup() -> Option<(Sandbox, PathBuf)> {
    let bin = common::bin()?;
    let sb = common::sandbox(&bin);
    let log = sb.install_fake_claude().unwrap();
    Some((sb, log))
}

#[test]
fn r01_attach_to_a_live_session_starts_nothing() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    let r = attach(&sb, &t.id);
    assert_eq!(r["tmux_session"], t.tmux.as_str(), "{r}");
    assert_eq!(r["runtime_id"], t.runtime_id.as_str(), "{r}");
    assert_ne!(r["resumed"], true, "{r}");
    assert_no_more_launches(&t.argv_log, 1);
    let v = view(&sb, &t.id);
    assert_eq!(v["runtime"], "LIVE", "{v}");
    assert_eq!(v["lifecycle"], "OPEN", "{v}");
    assert_eq!(arg_after(&launches(&t.argv_log)[0], "--session-id"), Some(sid.as_str()));
}

#[test]
fn r02_stop_then_attach_resumes_the_same_claude_session() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    wait_gone(&sb, &t.tmux);
    let r = attach(&sb, &t.id);
    assert_eq!(r["resumed"], true, "{r}");
    assert_eq!(r["tmux_session"], t.tmux.as_str(), "{r}");
    assert_ne!(r["runtime_id"], t.runtime_id.as_str(), "{r}");
    let all = wait_launches(&t.argv_log, 2);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(arg_after(&all[0], "--session-id"), Some(sid.as_str()));
    assert_resumes(&all, 1, &sid);
    wait_field(&sb, &t.id, "runtime", "STARTING");
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    assert!(has_session(&sb, &t.tmux));
}

#[test]
fn r03_a_killed_session_with_the_daemon_running_resumes_on_attach() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    kill_session(&sb, &t.tmux);
    let seen = poll("tmux_alive to turn false", || {
        let v = view(&sb, &t.id);
        (v["tmux_alive"] == false).then_some(v)
    });
    assert_eq!(seen["lifecycle"], "OPEN", "{seen}");
    // The daemon does not sweep a vanished session while it runs, so the recorded state stays.
    let first = field(&sb, &t.id, "runtime");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(field(&sb, &t.id, "runtime"), first);
    assert_eq!(first, "LIVE", "{seen}");
    let r = attach(&sb, &t.id);
    assert_eq!(r["resumed"], true, "{r}");
    assert_eq!(r["tmux_session"], t.tmux.as_str(), "{r}");
    assert_resumes(&wait_launches(&t.argv_log, 2), 1, &sid);
}

#[test]
fn r04_daemon_restart_with_the_session_alive_keeps_the_session_name() {
    let Some((sb, log)) = setup() else { return };
    let d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    d.stop().unwrap();
    let _again = Daemon::start(&sb).unwrap();
    assert!(has_session(&sb, &t.tmux), "the restart must leave the session running");
    let v = view(&sb, &t.id);
    assert_eq!(v["tmux_alive"], true, "{v}");
    assert_eq!(v["lifecycle"], "OPEN", "{v}");
    let r = attach(&sb, &t.id);
    assert_eq!(r["tmux_session"], t.tmux.as_str(), "{r}");
    if lobstah_e2e::original() {
        // Known defect of the original: it records the runtime as PAUSED after a restart, so attach
        // replaces the live session and resumes. The specification says to keep the runtime LIVE.
        assert_eq!(v["runtime"], "PAUSED", "{v}");
        assert_eq!(r["resumed"], true, "{r} {v}");
        assert_resumes(&wait_launches(&t.argv_log, 2), 1, &sid);
    } else {
        // The rewrite follows the specification: a restart keeps a live runtime LIVE and starts nothing.
        assert_eq!(v["runtime"], "LIVE", "{v}");
        assert_ne!(r["resumed"], true, "{r} {v}");
        assert_no_more_launches(&t.argv_log, 1);
        assert!(has_session(&sb, &t.tmux), "attach must not replace the live session");
    }
}

#[test]
fn r05_daemon_restart_with_the_session_gone_pauses_the_task_then_attach_resumes() {
    let Some((sb, log)) = setup() else { return };
    let d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    d.stop().unwrap();
    kill_session(&sb, &t.tmux);
    let _again = Daemon::start(&sb).unwrap();
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    let v = view(&sb, &t.id);
    assert_eq!(v["lifecycle"], "OPEN", "{v}");
    assert_eq!(v["tmux_alive"], false, "{v}");
    assert_eq!(v["recovery"], "RESUMABLE", "{v}");
    let r = attach(&sb, &t.id);
    assert_eq!(r["resumed"], true, "{r}");
    assert_resumes(&wait_launches(&t.argv_log, 2), 1, &sid);
}

#[test]
fn r05b_work_cut_off_mid_turn_is_interrupted_and_attach_asks_for_recover() {
    let Some((sb, log)) = setup() else { return };
    let d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": "hi"}));
    wait_field(&sb, &t.id, "turn", "WORKING");
    d.stop().unwrap();
    kill_session(&sb, &t.tmux);
    let _again = Daemon::start(&sb).unwrap();
    wait_field(&sb, &t.id, "runtime", "INTERRUPTED");
    let v = view(&sb, &t.id);
    assert_eq!(v["recovery"], "INTERRUPTED_WORK", "{v}");
    assert_eq!(v["lifecycle"], "OPEN", "{v}");
    let e = sb.rpc("task.attach", &json!({"selector": t.id})).unwrap_err();
    assert_eq!(e.code, "RECOVERY_REQUIRED", "{}", e.message);
    assert_no_more_launches(&t.argv_log, 1);
    assert_eq!(field(&sb, &t.id, "runtime"), "INTERRUPTED");
}

#[test]
fn r06_reopen_makes_the_task_open_and_attach_then_resumes() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    assert_eq!(sb.cli(&["done", &t.id]).unwrap().status, Some(0));
    wait_gone(&sb, &t.tmux);
    assert_eq!(sb.cli(&["reopen", &t.id]).unwrap().status, Some(0));
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    assert_no_more_launches(&t.argv_log, 1);
    assert!(!has_session(&sb, &t.tmux));
    let r = attach(&sb, &t.id);
    assert_eq!(r["resumed"], true, "{r}");
    assert_resumes(&wait_launches(&t.argv_log, 2), 1, &sid);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
}

#[test]
fn r07_attach_to_a_done_task_is_refused_and_starts_nothing() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    go_live(&sb, &t);
    assert_eq!(sb.cli(&["done", &t.id]).unwrap().status, Some(0));
    wait_gone(&sb, &t.tmux);
    let e = sb.rpc("task.attach", &json!({"selector": t.id})).unwrap_err();
    assert_eq!(e.code, "TASK_DONE", "{}", e.message);
    assert_no_more_launches(&t.argv_log, 1);
    assert!(!has_session(&sb, &t.tmux));
    assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
}

#[test]
fn r08_a_session_killed_before_any_hook_is_resumed_not_recreated() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    let first = wait_launches(&t.argv_log, 1).remove(0);
    let sid = arg_after(&first, "--session-id").unwrap().to_owned();
    assert_eq!(field(&sb, &t.id, "runtime"), "STARTING");
    kill_session(&sb, &t.tmux);
    let r = attach(&sb, &t.id);
    assert_eq!(r["resumed"], true, "{r}");
    // The wrapper had already told the daemon it started, so the original resumes.
    assert_resumes(&wait_launches(&t.argv_log, 2), 1, &sid);
}

#[test]
fn r09_resume_after_a_full_turn_keeps_the_turn() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": "hi"}));
    wait_field(&sb, &t.id, "turn", "WORKING");
    hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": sid, "last_assistant_message": "ok"}));
    wait_field(&sb, &t.id, "turn", "WAITING");
    sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    wait_gone(&sb, &t.tmux);
    assert_eq!(field(&sb, &t.id, "turn"), "WAITING");
    let r = attach(&sb, &t.id);
    assert_eq!(r["resumed"], true, "{r}");
    assert_resumes(&wait_launches(&t.argv_log, 2), 1, &sid);
    wait_field(&sb, &t.id, "runtime", "STARTING");
    let v = view(&sb, &t.id);
    assert_eq!(v["turn"], "WAITING", "{v}");
    assert_eq!(v["lifecycle"], "OPEN", "{v}");
}

/// Creates a task with Claude arguments, goes live, stops it and attaches. Returns every launch and the session id.
fn first_prompt_flow(sb: &Sandbox, log: PathBuf, claude_args: &[&str]) -> (Vec<Vec<String>>, String) {
    let cwd = sb.root().join("w").join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb
        .rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy(), "launch_args": claude_args}))
        .unwrap();
    let s = |k: &str| r[k].as_str().ok_or(format!("missing {k}: {r}")).unwrap().to_owned();
    let t = Task { id: s("task_id"), runtime_id: s("runtime_id"), tmux: s("tmux_session"), argv_log: log };
    let sid = go_live(sb, &t);
    sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
    wait_field(sb, &t.id, "runtime", "PAUSED");
    wait_gone(sb, &t.tmux);
    assert_eq!(attach(sb, &t.id)["resumed"], true);
    (wait_launches(&t.argv_log, 2), sid)
}

#[test]
fn r10_a_resume_keeps_the_options_and_does_not_send_the_first_prompt_again() {
    if lobstah_e2e::original() {
        return; // The Go original appends every stored argument on resume, so it sends the prompt again.
    }
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let (all, sid) = first_prompt_flow(&sb, log, &["--model", "opus", "first prompt text"]);
    assert_eq!(arg_after(&all[0], "--session-id"), Some(sid.as_str()));
    assert!(all[0].iter().any(|w| w == "first prompt text"), "{:?}", all[0]);
    assert_resumes(&all, 1, &sid);
    assert_eq!(arg_after(&all[1], "--model"), Some("opus"), "{:?}", all[1]);
    assert!(!all[1].iter().any(|w| w == "first prompt text"), "{:?}", all[1]);
}

#[test]
fn r11_a_task_made_with_only_a_prompt_resumes_without_it() {
    if lobstah_e2e::original() {
        return; // The Go original appends every stored argument on resume, so it sends the prompt again.
    }
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let (all, sid) = first_prompt_flow(&sb, log, &["only a prompt"]);
    assert!(all[0].iter().any(|w| w == "only a prompt"), "{:?}", all[0]);
    assert_resumes(&all, 1, &sid);
    assert!(!all[1].iter().any(|w| w == "only a prompt"), "{:?}", all[1]);
}
