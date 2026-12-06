//! Stage 5: the `recover` command (the `task.recover` RPC) and launch arguments that survive a resume.
//! Each test skips when `LOBSTAH_BIN` is unset. No test attaches a terminal.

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
    create_with(sb, argv_log, &[])
}

fn create_with(sb: &Sandbox, argv_log: PathBuf, launch_args: &[&str]) -> Task {
    let cwd = sb.root().join("w").join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    let p = json!({"origin": "desktop", "cwd": cwd.to_string_lossy(), "launch_args": launch_args});
    let r = sb.rpc("task.create", &p).unwrap();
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

const EXTRA: [&str; 2] = ["--effort", "low"];

/// A task cut off mid-turn and found INTERRUPTED after a daemon restart. Both daemons are returned so the first one's drop cannot clear the ready flag.
fn interrupted<'a>(sb: &'a Sandbox, log: PathBuf, args: &[&str]) -> (Task, String, [Daemon<'a>; 2]) {
    let d = common::started(sb);
    let t = create_with(sb, log, args);
    let sid = go_live(sb, &t);
    hook(sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": "hi"}));
    wait_field(sb, &t.id, "turn", "WORKING");
    d.stop().unwrap();
    kill_session(sb, &t.tmux);
    let again = Daemon::start(sb).unwrap();
    wait_field(sb, &t.id, "runtime", "INTERRUPTED");
    assert_eq!(field(sb, &t.id, "recovery"), "INTERRUPTED_WORK");
    (t, sid, [d, again])
}

fn recover(sb: &Sandbox, selector: &str, action: &str) -> Result<Value, lobstah_e2e::RpcError> {
    let p =
        if action.is_empty() { json!({"selector": selector}) } else { json!({"selector": selector, "action": action}) };
    sb.rpc("task.recover", &p)
}

/// The launch ends with the extra arguments, so they were replayed after the ones the daemon adds.
fn assert_extra(launch: &[String]) {
    assert!(launch.ends_with(&EXTRA.map(str::to_owned)), "{launch:?}");
}

#[test]
fn v01_a_recover_report_changes_nothing() {
    let Some((sb, log)) = setup() else { return };
    let t_log = log.clone();
    let (t, _sid, _d) = interrupted(&sb, log, &[]);
    let r = recover(&sb, &t.id, "").unwrap();
    assert_eq!(r["report"]["task_id"], t.id.as_str(), "{r}");
    assert_eq!(r["report"]["recovery"], "INTERRUPTED_WORK", "{r}");
    assert_ne!(r["started"], true, "{r}");
    assert_no_more_launches(&t_log, 1);
    assert!(!has_session(&sb, &t.tmux));
    let v = view(&sb, &t.id);
    assert_eq!(v["recovery"], "INTERRUPTED_WORK", "{v}");
    assert_eq!(v["runtime"], "INTERRUPTED", "{v}");
}

#[test]
fn v02_recover_resumes_the_same_claude_session_and_clears_the_block() {
    let Some((sb, log)) = setup() else { return };
    let (t, sid, _d) = interrupted(&sb, log, &[]);
    let r = recover(&sb, &t.id, "recover").unwrap();
    assert_eq!(r["started"], true, "{r}");
    assert_eq!(r["tmux_session"], t.tmux.as_str(), "{r}");
    assert_resumes(&wait_launches(&t.argv_log, 2), 1, &sid);
    wait_field(&sb, &t.id, "runtime", "STARTING");
    assert_eq!(field(&sb, &t.id, "recovery"), "RECOVERING");
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    assert!(has_session(&sb, &t.tmux));
    // Attach is no longer refused, and it starts nothing more.
    let a = attach(&sb, &t.id);
    assert_eq!(a["tmux_session"], t.tmux.as_str(), "{a}");
    assert_no_more_launches(&t.argv_log, 2);
}

#[test]
fn v03_leave_changes_no_state_and_attach_stays_refused() {
    let Some((sb, log)) = setup() else { return };
    let (t, _sid, _d) = interrupted(&sb, log, &[]);
    let r = recover(&sb, &t.id, "leave").unwrap();
    assert_ne!(r["started"], true, "{r}");
    assert_eq!(r["notice"], "Left paused.", "{r}");
    // The original ignores the INTERRUPTED_WORK to RESUMABLE change as an invalid transition.
    let v = view(&sb, &t.id);
    assert_eq!(v["recovery"], "INTERRUPTED_WORK", "{v}");
    assert_eq!(v["runtime"], "INTERRUPTED", "{v}");
    let e = sb.rpc("task.attach", &json!({"selector": t.id})).unwrap_err();
    assert_eq!(e.code, "RECOVERY_REQUIRED", "{}", e.message);
    assert_no_more_launches(&t.argv_log, 1);
    assert!(!has_session(&sb, &t.tmux));
}

#[test]
fn v04_recover_for_an_unknown_task_is_not_found() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    for action in ["", "recover", "leave"] {
        let e = recover(&sb, "no-such-task", action).unwrap_err();
        assert_eq!(e.code, "TASK_NOT_FOUND", "{action}: {}", e.message);
    }
}

#[test]
fn v05_recover_for_a_done_task_is_refused_and_starts_nothing() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    go_live(&sb, &t);
    assert_eq!(sb.cli(&["done", &t.id]).unwrap().status, Some(0));
    wait_gone(&sb, &t.tmux);
    let recovery_before = field(&sb, &t.id, "recovery");
    let e = recover(&sb, &t.id, "recover").unwrap_err();
    assert_eq!(e.code, "TASK_DONE", "{}", e.message);
    assert_eq!(field(&sb, &t.id, "recovery"), recovery_before);
    assert_no_more_launches(&t.argv_log, 1);
    assert!(!has_session(&sb, &t.tmux));
    assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
}

#[test]
fn v06_the_recover_command_prints_the_report_and_leaves_the_task_paused() {
    let Some((sb, log)) = setup() else { return };
    let (t, _sid, _d) = interrupted(&sb, log, &[]);
    // Stdin is empty. The original reads it as no decision and leaves the task alone.
    // The Rust command has no terminal and no `--yes`, so it asks nothing and exits 2 (SPEC section 33).
    let o = sb.cli(&["recover", &t.id]).unwrap();
    assert!(o.stdout.contains("Claude was working when the runtime disappeared.\n"), "{}", o.stdout);
    if lobstah_e2e::original() {
        assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
        assert!(o.stdout.ends_with("Left paused.\n"), "{}", o.stdout);
    } else {
        assert_eq!(o.status, Some(2), "{} {}", o.stdout, o.stderr);
        assert!(!o.stdout.contains("Left paused"), "{}", o.stdout);
    }
    assert_no_more_launches(&t.argv_log, 1);
    assert_eq!(field(&sb, &t.id, "recovery"), "INTERRUPTED_WORK");
    let none = sb.cli(&["recover", "no-such-task"]).unwrap();
    assert_ne!(none.status, Some(0), "{}", none.stdout);
}

#[test]
fn v07_launch_arguments_survive_stop_and_attach() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create_with(&sb, log, &EXTRA);
    let sid = go_live(&sb, &t);
    sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    wait_gone(&sb, &t.tmux);
    assert_eq!(attach(&sb, &t.id)["resumed"], true);
    let all = wait_launches(&t.argv_log, 2);
    assert_extra(&all[0]);
    assert_resumes(&all, 1, &sid);
    assert_extra(&all[1]);
}

#[test]
fn v08_launch_arguments_survive_a_daemon_restart_before_the_resume() {
    let Some((sb, log)) = setup() else { return };
    let d = common::started(&sb);
    let t = create_with(&sb, log, &EXTRA);
    let sid = go_live(&sb, &t);
    d.stop().unwrap();
    kill_session(&sb, &t.tmux);
    let _again = Daemon::start(&sb).unwrap();
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    assert_eq!(attach(&sb, &t.id)["resumed"], true);
    let all = wait_launches(&t.argv_log, 2);
    assert_resumes(&all, 1, &sid);
    assert_extra(&all[1]);
}

#[test]
fn v09_recover_replays_the_launch_arguments() {
    let Some((sb, log)) = setup() else { return };
    let (t, sid, _d) = interrupted(&sb, log, &EXTRA);
    assert_eq!(recover(&sb, &t.id, "recover").unwrap()["started"], true);
    let all = wait_launches(&t.argv_log, 2);
    assert_resumes(&all, 1, &sid);
    assert_extra(&all[1]);
}

/// Ids in the `interrupted` list of a recover summary. The list is omitted when empty.
fn interrupted_ids(r: &Value) -> Vec<String> {
    let list = r["summary"]["interrupted"].as_array().cloned().unwrap_or_default();
    list.iter().map(|t| t["id"].as_str().unwrap().to_owned()).collect()
}

// Go: internal/app/recovery.go:407 (empty selector returns the summary), :461 (interrupted list).
#[test]
fn v10_recover_without_a_selector_lists_only_interrupted_tasks() {
    let Some((sb, log)) = setup() else { return };
    let (t, _sid, _d) = interrupted(&sb, log.clone(), &[]);
    let other = create(&sb, log);
    let r = sb.rpc("task.recover", &json!({})).unwrap();
    let ids = interrupted_ids(&r);
    assert!(ids.contains(&t.id), "{r}");
    assert!(!ids.contains(&other.id), "{r}");
    assert!(r.get("report").is_none_or(Value::is_null), "{r}");
    assert_ne!(r["started"], true, "{r}");
}

// Go: internal/app/recovery.go:461 and internal/rpc/params.go:471 (omitted when empty).
#[test]
fn v11_the_summary_is_empty_when_no_task_is_interrupted() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    go_live(&sb, &t);
    let r = sb.rpc("task.recover", &json!({})).unwrap();
    assert!(interrupted_ids(&r).is_empty(), "{r}");
}

// Go: internal/cli/recover.go:40 (the exact text).
#[test]
fn v12_bare_recover_with_nothing_interrupted_says_so() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let o = sb.cli(&["recover"]).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert!(o.stdout.starts_with("Nothing needs recovery.\n"), "{}", o.stdout);
}

// Go: internal/cli/recover.go:63 (the one task is picked on empty stdin), :89 (its report), :98 (no decision, left paused).
#[test]
fn v13_bare_recover_names_an_interrupted_task_and_starts_nothing() {
    let Some((sb, log)) = setup() else { return };
    let (t, _sid, _d) = interrupted(&sb, log, &[]);
    let title = field(&sb, &t.id, "title");
    let o = sb.cli(&["recover"]).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert!(o.stdout.contains(&title), "{title}: {}", o.stdout);
    if lobstah_e2e::original() {
        assert!(o.stdout.ends_with("Left paused.\n"), "{}", o.stdout);
    } else {
        assert!(!o.stdout.contains("Left paused"), "{}", o.stdout);
    }
    assert_no_more_launches(&t.argv_log, 1);
    assert_eq!(field(&sb, &t.id, "recovery"), "INTERRUPTED_WORK");
}

// Go: internal/app/recovery.go:437 and :517 (recover on any task runs the resume with the stored session id).
#[test]
fn v14_recover_on_a_stopped_task_resumes_the_same_session() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    wait_gone(&sb, &t.tmux);
    let before = field(&sb, &t.id, "recovery");
    let r = recover(&sb, &t.id, "recover").unwrap();
    assert_eq!(r["started"], true, "{r}");
    assert_eq!(r["tmux_session"], t.tmux.as_str(), "{r}");
    assert_resumes(&wait_launches(&t.argv_log, 2), 1, &sid);
    wait_field(&sb, &t.id, "runtime", "STARTING");
    let after = field(&sb, &t.id, "recovery");
    // Observed on the original: no recovery state is ever set for a task that was not interrupted.
    assert_eq!((before.as_str(), after.as_str()), ("NONE", "NONE"));
}

/// New cases v15 to v20 skip for the original: it reads piped stdin and has no turn reset.
fn rust_only() -> Option<(Sandbox, PathBuf)> {
    if lobstah_e2e::original() {
        return None;
    }
    setup()
}

/// Stop the daemon, end the tmux session and restart, so the runtime is found gone.
fn lose_runtime<'a>(sb: &'a Sandbox, d: &Daemon<'a>, t: &Task) -> Daemon<'a> {
    d.stop().unwrap();
    kill_session(sb, &t.tmux);
    Daemon::start(sb).unwrap()
}

/// Send `SessionStart` for the resumed session and wait for LIVE. The old runtime id is fine: the task id finds the task.
fn resume_start(sb: &Sandbox, t: &Task, sid: &str) {
    let cwd = sb.root().join("w").join("proj");
    let p = json!({"hook_event_name": "SessionStart", "session_id": sid, "cwd": cwd.to_string_lossy(),
        "transcript_path": "", "source": "resume"});
    hook(sb, t, &p);
    wait_field(sb, &t.id, "runtime", "LIVE");
}

/// Recover with `--yes`, wait for the resumed launch at index 1, then report its start.
fn recover_and_start(sb: &Sandbox, t: &Task, sid: &str) {
    let o = sb.cli(&["recover", &t.id, "--yes"]).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert_resumes(&wait_launches(&t.argv_log, 2), 1, sid);
    resume_start(sb, t, sid);
}

#[test]
fn v15_bare_recover_without_a_terminal_lists_and_leaves_stdin_alone() {
    let Some((sb, log)) = rust_only() else { return };
    let (t, _sid, _d) = interrupted(&sb, log, &[]);
    let title = field(&sb, &t.id, "title");
    let o = sb.cli_stdin(&["recover"], "\n").unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert!(o.stdout.contains(&title), "{title}: {}", o.stdout);
    assert!(!o.stdout.contains("Left paused") && !o.stdout.contains('>'), "{}", o.stdout);
    assert_no_more_launches(&t.argv_log, 1);
    assert_eq!(field(&sb, &t.id, "runtime"), "INTERRUPTED");
}

#[test]
fn v16_recover_a_task_without_yes_or_a_terminal_exits_2_and_recovers_nothing() {
    let Some((sb, log)) = rust_only() else { return };
    let (t, _sid, _d) = interrupted(&sb, log, &[]);
    let o = sb.cli_stdin(&["recover", &t.id], "\n").unwrap();
    assert_eq!(o.status, Some(2), "{} {}", o.stdout, o.stderr);
    assert!(o.stderr.contains("--yes"), "{}", o.stderr);
    assert!(!o.stdout.contains("Left paused") && !o.stdout.contains('>'), "{}", o.stdout);
    assert_no_more_launches(&t.argv_log, 1);
    assert_eq!(field(&sb, &t.id, "runtime"), "INTERRUPTED");
}

#[test]
fn v17_recover_yes_with_several_tasks_and_no_name_refuses() {
    let Some((sb, log)) = rust_only() else { return };
    let d = common::started(&sb);
    let a = create(&sb, log.clone());
    let sid_a = go_live(&sb, &a);
    let b = create(&sb, log);
    let sid_b = arg_after(&wait_launches(&b.argv_log, 2)[1], "--session-id").unwrap().to_owned();
    let cwd = sb.root().join("w").join("proj");
    let start = json!({"hook_event_name": "SessionStart", "session_id": sid_b, "cwd": cwd.to_string_lossy(),
        "transcript_path": "", "source": "startup"});
    hook(&sb, &b, &start);
    wait_field(&sb, &b.id, "runtime", "LIVE");
    for (t, sid) in [(&a, &sid_a), (&b, &sid_b)] {
        hook(&sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": "hi"}));
        wait_field(&sb, &t.id, "turn", "WORKING");
    }
    d.stop().unwrap();
    kill_session(&sb, &a.tmux);
    kill_session(&sb, &b.tmux);
    let _again = Daemon::start(&sb).unwrap();
    for t in [&a, &b] {
        wait_field(&sb, &t.id, "runtime", "INTERRUPTED");
    }
    let o = sb.cli(&["recover", "--yes"]).unwrap();
    assert_eq!(o.status, Some(2), "{} {}", o.stdout, o.stderr);
    assert_no_more_launches(&a.argv_log, 2);
    for t in [&a, &b] {
        assert_eq!(field(&sb, &t.id, "runtime"), "INTERRUPTED");
    }
}

#[test]
fn v18_a_task_interrupted_while_working_waits_after_recovery() {
    let Some((sb, log)) = rust_only() else { return };
    let (t, sid, _d) = interrupted(&sb, log, &[]);
    assert_eq!(field(&sb, &t.id, "turn"), "WORKING");
    recover_and_start(&sb, &t, &sid);
    assert_eq!(field(&sb, &t.id, "turn"), "WAITING");
}

#[test]
fn v19_a_waiting_task_stays_waiting_and_a_new_task_stays_new() {
    let Some((sb, log)) = rust_only() else { return };
    let d = common::started(&sb);
    let t = create(&sb, log);
    let sid = go_live(&sb, &t);
    assert_eq!(field(&sb, &t.id, "turn"), "NEW");
    let d2 = lose_runtime(&sb, &d, &t);
    // A task with no work in flight is classified PAUSED, not INTERRUPTED (SPEC section 32.2).
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    recover_and_start(&sb, &t, &sid);
    assert_eq!(field(&sb, &t.id, "turn"), "NEW");
    hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": "hi"}));
    hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": sid}));
    wait_field(&sb, &t.id, "turn", "WAITING");
    let _d3 = lose_runtime(&sb, &d2, &t);
    wait_field(&sb, &t.id, "runtime", "PAUSED");
    let o = sb.cli(&["recover", &t.id, "--yes"]).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    wait_launches(&t.argv_log, 3);
    resume_start(&sb, &t, &sid);
    assert_eq!(field(&sb, &t.id, "turn"), "WAITING");
}

#[test]
fn v20_after_a_recovery_a_prompt_sets_working_and_stop_sets_waiting() {
    let Some((sb, log)) = rust_only() else { return };
    let (t, sid, _d) = interrupted(&sb, log, &[]);
    recover_and_start(&sb, &t, &sid);
    assert_eq!(field(&sb, &t.id, "turn"), "WAITING");
    let send = |p: Value| hook(&sb, &t, &p);
    send(json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": "again"}));
    wait_field(&sb, &t.id, "turn", "WORKING");
    send(json!({"hook_event_name": "Stop", "session_id": sid}));
    wait_field(&sb, &t.id, "turn", "WAITING");
}
