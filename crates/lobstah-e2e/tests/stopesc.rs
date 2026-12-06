//! Stage 17: `lobstah stop` ends the session and keeps the task open, `lobstah esc` presses Ctrl-C and sets WAITING (SPEC 31, 31.3, 77; DECISIONS 24).
//! The fake claude puts its pane in raw mode and records the bytes it receives, so Ctrl-C shows as the byte 0x03.
//! A lone ESC byte is never sent: the spec names Ctrl-C. A byte count cannot tell a second 0x03 from none, so a case compares all bytes.
//! The Go original has both commands with other rules (a confirmation-free stop that interrupts first, an esc that waits and restarts too),
//! and its `stop` ends sessions, so every case returns early when `LOBSTAH_ACC_ORIGINAL=1`.
//! Each test skips when `LOBSTAH_BIN` is unset.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);

macro_rules! with_task {
    ($sb:ident, $t:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let socket = $sb.env().iter().find(|(k, _)| k == "LOBSTAH_TMUX_SOCKET").map(|(_, v)| v.clone()).unwrap();
        assert!(socket.starts_with("acc-") && socket != "lobstah", "{socket}");
        let _argv_log = $sb.install_raw_recording_claude().unwrap();
        let _d = common::started(&$sb);
        let $t = started(&$sb, "proj");
        $body
    }};
}

struct Task {
    id: String,
    name: String,
    session: String,
    runtime_id: String,
    sid: String,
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

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

fn created(sb: &Sandbox, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    Task {
        name: name.to_owned(),
        session: r["tmux_session"].as_str().unwrap().to_owned(),
        runtime_id: r["runtime_id"].as_str().unwrap().to_owned(),
        id,
        sid,
    }
}

/// A task whose runtime is LIVE and whose fake claude runs in raw mode.
fn started(sb: &Sandbox, name: &str) -> Task {
    let t = created(sb, name);
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    poll("the fake claude", || log_blocks(sb, &t.sid).then_some(()));
    // The fake sets raw mode before it logs its arguments, so it is ready now.
    t
}

fn argv(sb: &Sandbox) -> String {
    std::fs::read_to_string(sb.root().join("claude-argv.log")).unwrap_or_default()
}

fn log_blocks(sb: &Sandbox, sid: &str) -> bool {
    argv(sb).contains(sid)
}

fn working(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "go"}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

fn alive(sb: &Sandbox, t: &Task) -> bool {
    sb.tmux(&["has-session", "-t", &t.session]).unwrap().status == Some(0)
}

fn cli(sb: &Sandbox, args: &[&str], task: Option<&str>) -> (Option<i32>, String, String) {
    let o = sb.cli_stopesc(args, task).unwrap();
    (o.status, o.stdout, o.stderr)
}

fn buffers(sb: &Sandbox) -> String {
    sb.tmux(&["list-buffers", "-F", "#{buffer_name}"]).unwrap().stdout
}

fn settle() {
    std::thread::sleep(Duration::from_millis(500));
}

/// The text of every daemon log file of the sandbox.
fn daemon_logs(sb: &Sandbox) -> String {
    let mut all = String::new(); // no-mut: the text grows
    for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with("daemon") {
            all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    all
}

#[test]
fn e01_stop_of_a_live_idle_task_ends_its_session_and_keeps_the_task_open() {
    with_task!(sb, t, {
        let title = field(&sb, &t.id, "title");
        assert!(alive(&sb, &t));
        let (status, stdout, stderr) = cli(&sb, &["stop", &t.id], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        assert_eq!(
            stdout,
            format!("Stopped Claude for: {title}\n  The task is still open. `lobstah attach` resumes it.\n")
        );
        poll("the session to end", || (!alive(&sb, &t)).then_some(()));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
        assert_eq!(field(&sb, &t.id, "runtime"), "PAUSED");
        assert_eq!(field(&sb, &t.id, "recovery"), "NONE");
        assert_eq!(field(&sb, &t.id, "claude_session_id"), t.sid);
    });
}

#[test]
fn e02_attach_after_stop_resumes_with_the_same_claude_session_id() {
    with_task!(sb, t, {
        assert_eq!(cli(&sb, &["stop", &t.id], None).0, Some(0));
        poll("the session to end", || (!alive(&sb, &t)).then_some(()));
        let r = sb.rpc("task.attach", &json!({"selector": t.id})).unwrap();
        assert_eq!(r["resumed"], true);
        poll("the new session", || (argv(&sb).matches(&t.sid).count() >= 2).then_some(()));
        assert!(alive(&sb, &t));
        let text = argv(&sb);
        assert!(text.contains(&format!("--resume\n{}\n", t.sid)), "{text}");
        assert_eq!(field(&sb, &t.id, "claude_session_id"), t.sid);
    });
}

#[test]
fn e03_stop_while_working_needs_no_flag_and_ends_the_turn() {
    with_task!(sb, t, {
        working(&sb, &t);
        let (status, stdout, stderr) = cli(&sb, &["stop", &t.id], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        poll("the session to end", || (!alive(&sb, &t)).then_some(()));
        assert_eq!((field(&sb, &t.id, "runtime").as_str(), field(&sb, &t.id, "turn").as_str()), ("PAUSED", "WAITING"));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    });
}

#[test]
fn e04_a_second_stop_is_a_no_op_with_its_own_text() {
    with_task!(sb, t, {
        let title = field(&sb, &t.id, "title");
        assert_eq!(cli(&sb, &["stop", &t.id], None).0, Some(0));
        let (status, stdout, stderr) = cli(&sb, &["stop", &t.id], None);
        assert_eq!(status, Some(0), "{stderr}");
        assert_eq!(stdout, format!("{title} has no running Claude.\n"));
        assert_eq!(field(&sb, &t.id, "runtime"), "PAUSED");
    });
}

#[test]
fn e05_stop_of_a_done_task_changes_nothing() {
    with_task!(sb, t, {
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        let title = field(&sb, &t.id, "title");
        let (status, stdout, stderr) = cli(&sb, &["stop", &t.id], None);
        assert_eq!(status, Some(0), "{stderr}");
        assert_eq!(stdout, format!("{title} has no running Claude.\n"));
        assert_eq!((field(&sb, &t.id, "lifecycle").as_str(), field(&sb, &t.id, "runtime").as_str()), ("DONE", "NONE"));
    });
}

#[test]
fn e06_stop_with_no_argument_uses_the_task_of_the_terminal() {
    with_task!(sb, t, {
        let (status, stdout, stderr) = cli(&sb, &["stop"], Some(&t.id));
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        assert!(stdout.starts_with("Stopped Claude for:"), "{stdout}");
        poll("the session to end", || (!alive(&sb, &t)).then_some(()));
    });
}

#[test]
fn e07_stop_with_no_argument_and_no_terminal_task_is_a_usage_error() {
    with_task!(sb, t, {
        let (status, stdout, stderr) = cli(&sb, &["stop"], None);
        assert_eq!(status, Some(2), "{stdout} {stderr}");
        assert!(stdout.is_empty() && stderr.contains("LOBSTAH_TASK_ID"), "{stdout} {stderr}");
        assert!(alive(&sb, &t));
    });
}

#[test]
fn e08_stop_of_an_unknown_task_fails_and_touches_no_session() {
    with_task!(sb, t, {
        let (status, stdout, stderr) = cli(&sb, &["stop", "zzzzzz-no-such-task"], None);
        assert_eq!(status, Some(1), "{stdout} {stderr}");
        assert!(stdout.is_empty() && !stderr.is_empty());
        assert!(alive(&sb, &t));
        assert_eq!(field(&sb, &t.id, "runtime"), "LIVE");
    });
}

#[test]
fn e09_stop_leaves_the_session_of_another_task_alive() {
    with_task!(sb, a, {
        let b = started(&sb, "other");
        assert_eq!(cli(&sb, &["stop", &a.id], None).0, Some(0));
        poll("the session to end", || (!alive(&sb, &a)).then_some(()));
        assert!(alive(&sb, &b));
        assert_eq!((field(&sb, &b.id, "runtime").as_str(), field(&sb, &b.id, "lifecycle").as_str()), ("LIVE", "OPEN"));
    });
}

#[test]
fn e10_stop_json_prints_the_daemon_result() {
    with_task!(sb, t, {
        let (status, stdout, stderr) = cli(&sb, &["stop", "--json", &t.id], None);
        assert_eq!(status, Some(0), "{stderr}");
        let v: Value = serde_json::from_str(stdout.trim()).unwrap();
        assert_eq!((v["task_id"].as_str(), v["lifecycle"].as_str()), (Some(t.id.as_str()), Some("OPEN")));
        assert!(v.get("already_stopped").is_none(), "{v}");
        let (_, again, _) = cli(&sb, &["stop", "--json", &t.id], None);
        assert_eq!(serde_json::from_str::<Value>(again.trim()).unwrap()["already_stopped"], true);
    });
}

#[test]
fn e11_esc_on_an_idle_task_is_a_no_op_and_sends_nothing() {
    with_task!(sb, t, {
        let title = field(&sb, &t.id, "title");
        let (status, stdout, stderr) = cli(&sb, &["esc", &t.id], None);
        assert_eq!(status, Some(0), "{stderr}");
        assert_eq!(stdout, format!("{title} has no working turn to interrupt.\n"));
        settle();
        assert!(sb.pane_input(&t.name).is_empty() && alive(&sb, &t));
    });
}

#[test]
fn e12_esc_on_a_working_task_sends_exactly_one_ctrl_c_and_keeps_the_session() {
    with_task!(sb, t, {
        working(&sb, &t);
        let title = field(&sb, &t.id, "title");
        let (status, stdout, stderr) = cli(&sb, &["esc", &t.id], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        assert_eq!(stdout, format!("Interrupted: {title}\n  Ready for your next instruction.\n"));
        settle();
        assert_eq!(sb.pane_input(&t.name), vec![0x03]);
        assert!(alive(&sb, &t));
        assert_eq!((field(&sb, &t.id, "runtime").as_str(), field(&sb, &t.id, "recovery").as_str()), ("LIVE", "NONE"));
        assert_eq!(field(&sb, &t.id, "turn"), "WAITING");
        // A late Stop hook changes nothing. A new prompt starts a new turn.
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "x"}));
        assert_eq!(field(&sb, &t.id, "turn"), "WAITING");
        working(&sb, &t);
    });
}

#[test]
fn e13_esc_on_a_stopped_task_is_a_no_op_and_sends_nothing() {
    with_task!(sb, t, {
        working(&sb, &t);
        assert_eq!(cli(&sb, &["stop", &t.id], None).0, Some(0));
        poll("the session to end", || (!alive(&sb, &t)).then_some(()));
        let before = (field(&sb, &t.id, "runtime"), field(&sb, &t.id, "turn"), field(&sb, &t.id, "recovery"));
        let (status, stdout, _) = cli(&sb, &["esc", &t.id], None);
        assert_eq!(status, Some(0));
        assert!(stdout.contains("has no working turn to interrupt."), "{stdout}");
        assert_eq!(before, (field(&sb, &t.id, "runtime"), field(&sb, &t.id, "turn"), field(&sb, &t.id, "recovery")));
        assert!(!alive(&sb, &t));
    });
}

#[test]
fn e14_esc_to_one_task_does_not_reach_the_pane_of_another() {
    with_task!(sb, a, {
        let b = started(&sb, "other");
        working(&sb, &a);
        assert_eq!(cli(&sb, &["esc", &a.id], None).0, Some(0));
        settle();
        assert_eq!(sb.pane_input(&a.name), vec![0x03]);
        assert!(sb.pane_input(&b.name).is_empty());
        assert_eq!(field(&sb, &b.id, "turn"), "NEW");
    });
}

#[test]
fn e15_esc_restart_on_a_working_task_restarts_the_session_with_the_same_id() {
    with_task!(sb, t, {
        working(&sb, &t);
        let title = field(&sb, &t.id, "title");
        let (status, stdout, stderr) = cli(&sb, &["esc", "--restart", &t.id], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        assert_eq!(stdout, format!("Restarted: {title}\n  Send an instruction when it is up.\n"));
        poll("the new session", || (alive(&sb, &t) && argv(&sb).matches(&t.sid).count() >= 2).then_some(()));
        assert_eq!(field(&sb, &t.id, "recovery"), "NONE");
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
        assert_eq!(field(&sb, &t.id, "claude_session_id"), t.sid);
    });
}

#[test]
fn e16_esc_json_marks_idle_and_neither_command_leaves_a_buffer_or_a_title_in_the_log() {
    with_task!(sb, t, {
        sb.rpc("task.rename", &json!({"selector": t.id, "title": "Zebrafish Quartz plan"})).unwrap();
        let (status, stdout, _) = cli(&sb, &["esc", "--json", &t.id], None);
        assert_eq!(status, Some(0));
        let v: Value = serde_json::from_str(stdout.trim()).unwrap();
        assert_eq!((v["already_idle"].clone(), v["title"].clone()), (json!(true), json!("Zebrafish Quartz plan")));
        working(&sb, &t);
        assert_eq!(cli(&sb, &["esc", &t.id], None).0, Some(0));
        assert_eq!(cli(&sb, &["stop", &t.id], None).0, Some(0));
        assert_eq!(buffers(&sb).trim(), "");
        let logs = daemon_logs(&sb);
        assert!(!logs.contains("Zebrafish"), "{logs}");
    });
}

#[test]
fn e17_esc_on_a_working_task_returns_at_once_and_keeps_the_same_session() {
    with_task!(sb, t, {
        working(&sb, &t);
        let start = Instant::now();
        let (status, stdout, stderr) = cli(&sb, &["esc", &t.id], None);
        let took = start.elapsed();
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        assert!(took < Duration::from_secs(3), "{took:?}");
        assert_eq!(field(&sb, &t.id, "turn"), "WAITING");
        settle();
        assert_eq!(sb.pane_input(&t.name), vec![0x03]);
        assert!(alive(&sb, &t));
        assert_eq!(field(&sb, &t.id, "runtime"), "LIVE");
        let text = argv(&sb);
        assert_eq!(text.matches(&t.sid).count(), 1, "{text}");
        assert!(!text.contains("--resume"), "{text}");
    });
}

#[test]
fn e18_esc_restart_on_a_live_idle_task_restarts_it_with_resume() {
    with_task!(sb, t, {
        let (status, stdout, stderr) = cli(&sb, &["esc", "--restart", &t.id], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        assert!(stdout.starts_with("Restarted: "), "{stdout}");
        poll("the new session", || (alive(&sb, &t) && argv(&sb).matches(&t.sid).count() >= 2).then_some(()));
        assert!(argv(&sb).contains(&format!("--resume\n{}\n", t.sid)), "{}", argv(&sb));
    });
}

#[test]
fn e19_esc_on_a_working_task_whose_session_is_gone_fails_and_changes_nothing() {
    with_task!(sb, t, {
        working(&sb, &t);
        assert_eq!(sb.tmux(&["kill-session", "-t", &t.session]).unwrap().status, Some(0));
        poll("the session to end", || (!alive(&sb, &t)).then_some(()));
        settle();
        assert_eq!(field(&sb, &t.id, "turn"), "WORKING");
        let before = (field(&sb, &t.id, "runtime"), field(&sb, &t.id, "turn"), field(&sb, &t.id, "updated_at"));
        let (status, stdout, stderr) = cli(&sb, &["esc", &t.id], None);
        assert_eq!(status, Some(1), "{stdout} {stderr}");
        assert!(stdout.is_empty() && stderr.contains("--restart"), "{stdout} {stderr}");
        assert_eq!(before, (field(&sb, &t.id, "runtime"), field(&sb, &t.id, "turn"), field(&sb, &t.id, "updated_at")));
        assert_eq!(argv(&sb).matches(&t.sid).count(), 1);
    });
}
