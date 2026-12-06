//! Stage 24: the input queue, the injection marker and `task.send` (SPEC 22, 23). No CLI command sends text in
//! this build, so the cases call the RPC. The fake claude records what its pane receives and turns bracketed paste on.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);

macro_rules! with_task {
    ($sb:ident, $d:ident, $t:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let socket = $sb.env().iter().find(|(k, _)| k == "LOBSTAH_TMUX_SOCKET").map(|(_, v)| v.clone()).unwrap();
        assert!(socket.starts_with("acc-") && socket != "lobstah", "{socket}");
        let _argv_log = $sb.install_recording_claude().unwrap();
        let $d = common::started(&$sb);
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

/// A task with a session and a runtime id. No `SessionStart` yet, so its runtime is not LIVE.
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

fn started(sb: &Sandbox, name: &str) -> Task {
    let t = created(sb, name);
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    poll("the fake claude", || (!sb.pane_input(&t.name).is_empty() || fake_up(sb, &t)).then_some(()));
    t
}

/// The fake claude logs its arguments once it runs, so a paste after that finds it reading the pane.
fn fake_up(sb: &Sandbox, t: &Task) -> bool {
    let out = sb.tmux(&["capture-pane", "-p", "-t", &t.session]).unwrap();
    out.status == Some(0) && std::fs::read_to_string(sb.root().join("claude-argv.log")).is_ok_and(|l| l.contains("---"))
}

fn stop(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "done"}));
}

fn prompt(sb: &Sandbox, t: &Task, text: &str) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": text}));
}

fn send(sb: &Sandbox, t: &Task, text: &str) -> Result<Value, lobstah_e2e::RpcError> {
    sb.rpc("task.send", &json!({"task": t.id, "text": text, "source": "telegram"}))
}

fn pasted(text: &str) -> Vec<u8> {
    format!("\u{1b}[200~{text}\u{1b}[201~\n").into_bytes()
}

fn settle() {
    std::thread::sleep(Duration::from_millis(400));
}

fn wait_pane(sb: &Sandbox, t: &Task, want: &[u8]) {
    poll("the paste", || (sb.pane_input(&t.name).len() >= want.len()).then_some(()));
    settle();
    assert_eq!(String::from_utf8_lossy(&sb.pane_input(&t.name)), String::from_utf8_lossy(want));
}

fn buffers(sb: &Sandbox) -> String {
    sb.tmux(&["list-buffers", "-F", "#{buffer_name}"]).unwrap().stdout
}

fn work(sb: &Sandbox, t: &Task) {
    prompt(sb, t, "start");
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

#[test]
fn s01_a_send_to_an_idle_live_session_is_one_paste_with_multiline_and_unicode_kept() {
    with_task!(sb, d, t, {
        let _ = &d;
        let text = "line one\n\tline two: caf\u{e9} \u{1f99e} \u{4e2d}\u{6587}\n\nlast";
        assert_eq!(send(&sb, &t, text).unwrap()["result"], "injected");
        wait_pane(&sb, &t, &pasted(text));
        assert!(buffers(&sb).trim().is_empty(), "{}", buffers(&sb));
    });
}

#[test]
fn s02_a_send_during_working_queues_and_stop_delivers_in_fifo_order() {
    with_task!(sb, d, t, {
        let _ = &d;
        work(&sb, &t);
        assert_eq!(send(&sb, &t, "first one").unwrap()["pending"], 1);
        assert_eq!(send(&sb, &t, "second one").unwrap()["pending"], 2);
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
        stop(&sb, &t);
        wait_pane(&sb, &t, &pasted("first one"));
        assert_eq!(field(&sb, &t.id, "turn"), "WORKING");
        prompt(&sb, &t, "first one");
        stop(&sb, &t);
        wait_pane(&sb, &t, &[pasted("first one"), pasted("second one")].concat());
        prompt(&sb, &t, "second one");
        stop(&sb, &t);
        poll("WAITING", || (field(&sb, &t.id, "turn") == "WAITING").then_some(()));
    });
}

#[test]
fn s03_the_queue_survives_a_daemon_restart() {
    with_task!(sb, d, t, {
        work(&sb, &t);
        send(&sb, &t, "kept across restart").unwrap();
        d.stop().unwrap();
        let _again = common::started(&sb);
        assert_eq!(view(&sb, &t.id).unwrap()["pending_inputs"], 1);
        stop(&sb, &t);
        wait_pane(&sb, &t, &pasted("kept across restart"));
    });
}

#[test]
fn s04_done_and_no_runtime_are_refused_with_the_route_named_and_nothing_stored() {
    with_task!(sb, d, t, {
        let _ = &d;
        let fresh = created(&sb, "fresh");
        let e = send(&sb, &fresh, "hello").unwrap_err();
        assert!(e.message.contains("resume_then_inject"), "{e:?}");
        sb.rpc("task.archive", &json!({"selector": t.id, "force": true})).unwrap();
        let e = send(&sb, &t, "hello").unwrap_err();
        assert_eq!(e.code, "TASK_DONE");
        assert!(e.message.contains("needs_reopen"), "{e:?}");
        assert!(view(&sb, &t.id).unwrap().get("pending_inputs").is_none());
        assert!(view(&sb, &fresh.id).unwrap().get("pending_inputs").is_none());
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
    });
}

#[test]
fn s05_shell_metacharacters_arrive_as_literal_text() {
    with_task!(sb, d, t, {
        let _ = &d;
        let text = "$(touch pwned) `touch pwned2` \"q\" 'q' -rf --help ; echo hi | cat > x & \\ #{session_name} %1";
        assert_eq!(send(&sb, &t, text).unwrap()["result"], "injected");
        wait_pane(&sb, &t, &pasted(text));
        assert!(!sb.root().join("w").join("proj").join("pwned").exists());
        assert!(!sb.root().join("pwned").exists() && !sb.root().join("pwned2").exists());
    });
}

#[test]
fn s06_the_pending_count_shows_in_list_json_and_text() {
    with_task!(sb, d, t, {
        let _ = &d;
        work(&sb, &t);
        send(&sb, &t, "one").unwrap();
        send(&sb, &t, "two").unwrap();
        assert_eq!(view(&sb, &t.id).unwrap()["pending_inputs"], 2);
        let o = sb.cli(&["list"]).unwrap();
        assert!(o.stdout.contains("[2 queued]"), "{}", o.stdout);
        let o = sb.cli(&["list", "--json"]).unwrap();
        assert!(o.stdout.contains("\"pending_inputs\":2"), "{}", o.stdout);
    });
}

#[test]
fn s07_the_daemon_log_holds_no_input_text() {
    with_task!(sb, d, t, {
        let marker = "ZQ-secret-marker-7731";
        send(&sb, &t, &format!("{marker} injected")).unwrap();
        work(&sb, &t);
        send(&sb, &t, &format!("{marker} queued")).unwrap();
        let e = sb.rpc("task.send", &json!({"task": t.id, "text": format!("{marker}\u{1b}"), "source": "telegram"}));
        assert!(!e.unwrap_err().message.contains(marker));
        d.stop().unwrap();
        let mut logs = 0; // no-mut: counts the log files read
        for entry in std::fs::read_dir(sb.root()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("daemon") && (name.ends_with(".out") || name.ends_with(".err")) {
                logs += 1;
                assert!(!std::fs::read_to_string(entry.path()).unwrap().contains(marker), "{name}");
            }
        }
        assert!(logs > 0);
    });
}

#[test]
fn s08_a_deleted_task_drops_its_queue() {
    with_task!(sb, d, t, {
        let _ = &d;
        work(&sb, &t);
        send(&sb, &t, "gone soon").unwrap();
        sb.rpc("task.delete", &json!({"selector": t.id, "confirm": true, "force": true})).unwrap();
        assert!(view(&sb, &t.id).is_none());
        assert_eq!(send(&sb, &t, "x").unwrap_err().code, "TASK_NOT_FOUND");
    });
}

#[test]
fn s09_an_interrupted_task_is_refused_with_recovery_required_and_nothing_stored() {
    with_task!(sb, d, t, {
        work(&sb, &t);
        d.stop().unwrap();
        let o = sb.tmux(&["kill-session", "-t", &t.session]).unwrap();
        assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
        let _again = common::started(&sb);
        poll("INTERRUPTED_WORK", || (field(&sb, &t.id, "recovery") == "INTERRUPTED_WORK").then_some(()));
        let e = send(&sb, &t, "hello").unwrap_err();
        assert_eq!(e.code, "RECOVERY_REQUIRED");
        assert!(e.message.contains("needs_recovery"), "{e:?}");
        assert!(view(&sb, &t.id).unwrap().get("pending_inputs").is_none());
    });
}

#[test]
fn s10_a_second_send_queues_because_the_first_set_the_turn_working() {
    with_task!(sb, d, t, {
        let _ = &d;
        assert_eq!(send(&sb, &t, "one").unwrap()["result"], "injected");
        assert_eq!(field(&sb, &t.id, "turn"), "WORKING");
        let r = send(&sb, &t, "two").unwrap();
        assert_eq!((r["result"].as_str(), r["pending"].as_u64()), (Some("queued"), Some(1)));
        wait_pane(&sb, &t, &pasted("one"));
        prompt(&sb, &t, "one");
        stop(&sb, &t);
        wait_pane(&sb, &t, &[pasted("one"), pasted("two")].concat());
    });
}
