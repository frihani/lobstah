//! Stage 15: `lobstah run` types a chosen command into the pane of one task as `! command`.
//! The fake claude records what its pane receives, so a case can assert the exact bytes. It turns bracketed
//! paste on, as Claude Code does, so a paste arrives between `ESC[200~` and `ESC[201~`.
//! The terminal path (the picker and the prompt) needs a tty and is covered by unit tests only.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);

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
        let _argv_log = $sb.install_recording_claude().unwrap();
        let _d = common::started(&$sb);
        let $t = started(&$sb, "proj");
        $body
    }};
}

struct Task {
    id: String,
    name: String,
    short: String,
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
        short: field(sb, &id, "short_id"),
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

fn stop(sb: &Sandbox, t: &Task, reply: &str) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": reply}));
}

fn fenced(command: &str) -> String {
    format!("Run this.\n```sh\n! {command}\n```\n")
}

/// The bytes a pane gets for one pasted line.
fn pasted(command: &str) -> Vec<u8> {
    format!("\u{1b}[200~! {command}\u{1b}[201~\n").into_bytes()
}

fn run(sb: &Sandbox, args: &[&str], task: Option<&str>) -> (Option<i32>, String, String) {
    let extra: Vec<(&str, String)> = task.map(|id| ("LOBSTAH_TASK_ID", id.to_owned())).into_iter().collect();
    let o = sb.cli_run(args, &extra).unwrap();
    (o.status, o.stdout, o.stderr)
}

/// Waits for the first bytes in the pane log, then compares all of them with one pasted line.
fn expect_paste(sb: &Sandbox, name: &str, command: &str) {
    poll("the paste", || (!sb.pane_input(name).is_empty()).then_some(()));
    settle();
    assert_eq!(String::from_utf8_lossy(&sb.pane_input(name)), String::from_utf8_lossy(&pasted(command)));
}

fn settle() {
    std::thread::sleep(Duration::from_millis(400));
}

fn buffers(sb: &Sandbox) -> String {
    sb.tmux(&["list-buffers", "-F", "#{buffer_name}"]).unwrap().stdout
}

fn files_under(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() && name != "w" {
            files_under(&path, found);
        } else if path.is_file() && !name.starts_with("claude-input-") && !name.contains(".db") {
            found.push(path);
        }
    }
}

#[test]
fn s01_pick_one_with_yes_sends_exactly_the_bang_line_once() {
    with_task!(sb, t, {
        stop(&sb, &t, &fenced("make test"));
        let (status, stdout, stderr) = run(&sb, &["run", &t.id, "--pick", "1", "--yes"], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        assert_eq!(stdout, format!("sent to {}: make test\n", t.short));
        expect_paste(&sb, &t.name, "make test");
        settle();
        assert_eq!(sb.pane_input(&t.name), pasted("make test"));
    });
}

#[test]
fn s02_quotes_dollar_backticks_semicolon_pipe_redirect_and_backslash_arrive_byte_for_byte() {
    with_task!(sb, t, {
        let command = r#"echo "a b" 'c' $HOME `d`; x | y > z \\ end"#;
        stop(&sb, &t, &fenced(command));
        let (status, stdout, stderr) = run(&sb, &["run", &t.id, "--pick", "1", "--yes"], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        poll("the paste", || (!sb.pane_input(&t.name).is_empty()).then_some(()));
        settle();
        assert_eq!(sb.pane_input(&t.name), pasted(command));
    });
}

#[test]
fn s03_a_pick_past_the_offer_fails_and_sends_nothing() {
    with_task!(sb, t, {
        stop(&sb, &t, &fenced("make test"));
        for n in ["2", "11"] {
            let (status, _, stderr) = run(&sb, &["run", &t.id, "--pick", n, "--yes"], None);
            assert_eq!(status, Some(1), "{stderr}");
            assert!(stderr.contains("no number"), "{stderr}");
        }
        let (status, _, _) = run(&sb, &["run", &t.id, "--pick", "0", "--yes"], None);
        assert_eq!(status, Some(2));
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
    });
}

#[test]
fn s04_a_working_task_is_refused_and_the_pane_receives_nothing() {
    with_task!(sb, t, {
        stop(&sb, &t, &fenced("make test"));
        hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "go"}));
        poll("WORKING", || (field(&sb, &t.id, "turn") == "WORKING").then_some(()));
        let (status, _, stderr) = run(&sb, &["run", &t.id, "--pick", "1", "--yes"], None);
        assert_eq!(status, Some(1), "{stderr}");
        assert!(stderr.contains("working"), "{stderr}");
        let (status, _, _) = run(&sb, &["run", &t.id, "--yes", "--", "echo hi"], None);
        assert_eq!(status, Some(1));
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
        assert_eq!(field(&sb, &t.id, "turn"), "WORKING");
    });
}

#[test]
fn s05_a_task_whose_runtime_is_not_live_is_refused() {
    with_task!(sb, t, {
        let idle = created(&sb, "idle");
        assert_ne!(field(&sb, &idle.id, "runtime"), "LIVE");
        let (status, _, stderr) = run(&sb, &["run", &idle.id, "--yes", "--", "echo hi"], None);
        assert_eq!(status, Some(1), "{stderr}");
        assert!(stderr.contains("no live"), "{stderr}");
        settle();
        assert!(sb.pane_input(&idle.name).is_empty() && sb.pane_input(&t.name).is_empty());
    });
}

#[test]
fn s06_a_done_task_is_refused() {
    with_task!(sb, t, {
        stop(&sb, &t, &fenced("make test"));
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        let (status, _, stderr) = run(&sb, &["run", &t.id, "--pick", "1", "--yes"], None);
        assert_eq!(status, Some(1), "{stderr}");
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
    });
}

#[test]
fn s07_an_offer_that_changed_between_list_and_run_is_refused() {
    with_task!(sb, t, {
        let old = "old-cmd-xyz";
        stop(&sb, &t, &fenced(old));
        let sent = |text: &str, source: &str| {
            sb.rpc("task.run", &json!({"selector": t.id, "command": text, "source": source}))
        };
        assert_eq!(sent("never-offered", "offer").unwrap_err().code, "INVALID_REQUEST");
        for i in 0..10 {
            stop(&sb, &t, &fenced(&format!("new-{i}")));
        }
        let got = sent(old, "offer").unwrap_err();
        assert!(got.message.contains("no longer offered") && !got.message.contains(old), "{got:?}");
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
        assert_eq!(sent("new-9", "offer").unwrap()["sent"], true);
    });
}

#[test]
fn s08_a_typed_command_after_the_dashes_sends_the_bang_line() {
    with_task!(sb, t, {
        let (status, stdout, stderr) = run(&sb, &["run", &t.id, "--yes", "--", "echo hi"], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        assert_eq!(stdout, format!("sent to {}: echo hi\n", t.short));
        expect_paste(&sb, &t.name, "echo hi");
    });
}

#[test]
fn s09_a_typed_command_with_bad_text_is_refused_and_nothing_is_sent() {
    with_task!(sb, t, {
        let long = "a".repeat(1001);
        for bad in ["echo\thi", "echo \u{1}x", "echo \u{a0}x", "echo \"x", "echo 'x", "ab\\", long.as_str()] {
            let (status, _, stderr) = run(&sb, &["run", &t.id, "--yes", "--", bad], None);
            assert_eq!(status, Some(1), "{bad:?} {stderr}");
        }
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
        let ok = "a".repeat(1000);
        let (status, _, _) = run(&sb, &["run", &t.id, "--yes", "--", ok.as_str()], None);
        assert_eq!(status, Some(0));
    });
}

#[test]
fn s10_without_a_terminal_and_without_yes_nothing_is_sent_and_the_code_is_2() {
    with_task!(sb, t, {
        stop(&sb, &t, &fenced("make test"));
        for args in [
            vec!["run", t.id.as_str(), "--pick", "1"],
            vec!["run", t.id.as_str(), "--", "echo hi"],
            vec!["run", t.id.as_str()],
            vec!["run", t.id.as_str(), "--yes"],
        ] {
            let (status, _, stderr) = run(&sb, &args, None);
            assert_eq!(status, Some(2), "{args:?} {stderr}");
        }
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
    });
}

#[test]
fn s11_the_terminal_task_id_picks_the_task_and_a_wrong_id_sends_nothing() {
    with_task!(sb, t, {
        let other = started(&sb, "other");
        stop(&sb, &t, &fenced("make test"));
        stop(&sb, &other, &fenced("make other"));
        let (status, _, stderr) = run(&sb, &["run", "--pick", "1", "--yes"], Some("no-such-id"));
        assert_eq!(status, Some(1), "{stderr}");
        let (status, _, _) = run(&sb, &["run", "--pick", "1", "--yes"], Some(&t.short));
        assert_eq!(status, Some(1), "a short id is not the exact id");
        settle();
        assert!(sb.pane_input(&t.name).is_empty() && sb.pane_input(&other.name).is_empty());
        let (status, _, stderr) = run(&sb, &["run", "--pick", "1", "--yes"], Some(&t.id));
        assert_eq!(status, Some(0), "{stderr}");
        expect_paste(&sb, &t.name, "make test");
    });
}

#[test]
fn s12_the_command_text_is_in_no_daemon_or_cli_log() {
    with_task!(sb, t, {
        let secret = "echo SECRETMARK-7431-zq";
        stop(&sb, &t, &fenced(secret));
        run(&sb, &["run", &t.id, "--pick", "1", "--yes"], None);
        let (status, _, _) = run(&sb, &["run", &t.id, "--yes", "--", "echo TYPEDMARK-5512-zq"], None);
        assert_eq!(status, Some(0));
        poll("the paste", || (sb.pane_input(&t.name).len() > 40).then_some(()));
        let mut found = Vec::new(); // no-mut: the walk collects
        files_under(sb.root(), &mut found);
        assert!(found.iter().any(|p| p.extension().is_some_and(|e| e == "err")), "{found:?}");
        for path in found {
            let bytes = std::fs::read(&path).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            let is_cli = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("run-"));
            assert!(is_cli || !text.contains("MARK-"), "{}", path.display());
            assert!(!text.contains("TYPEDMARK") || is_cli, "{}", path.display());
        }
    });
}

#[test]
fn s13_no_tmux_buffer_is_left_after_a_send_or_a_failed_send() {
    with_task!(sb, t, {
        let other = started(&sb, "other");
        let (status, _, _) = run(&sb, &["run", &t.id, "--yes", "--", "echo hi"], None);
        assert_eq!(status, Some(0));
        expect_paste(&sb, &t.name, "echo hi");
        assert_eq!(buffers(&sb).trim(), "");
        let killed = sb.tmux(&["kill-session", "-t", &t.session]).unwrap();
        assert_eq!(killed.status, Some(0), "{}", killed.stderr);
        let (status, _, _) = run(&sb, &["run", &t.id, "--yes", "--", "echo gone"], None);
        assert_eq!(status, Some(1));
        assert_eq!(buffers(&sb).trim(), "");
        assert!(sb.pane_input(&other.name).is_empty());
    });
}

#[test]
fn s14_the_session_of_another_task_receives_nothing() {
    with_task!(sb, t, {
        let other = started(&sb, "other");
        stop(&sb, &t, &fenced("make test"));
        let (status, _, _) = run(&sb, &["run", &t.id, "--pick", "1", "--yes"], None);
        assert_eq!(status, Some(0));
        expect_paste(&sb, &t.name, "make test");
        settle();
        assert!(sb.pane_input(&other.name).is_empty());
        let (status, _, _) = run(&sb, &["run", &other.short, "--yes", "--", "echo two"], None);
        assert_eq!(status, Some(0));
        expect_paste(&sb, &other.name, "echo two");
        assert_eq!(sb.pane_input(&t.name), pasted("make test"));
    });
}

#[test]
fn s15_json_prints_the_rpc_result() {
    with_task!(sb, t, {
        let (status, stdout, stderr) = run(&sb, &["run", &t.id, "--yes", "--json", "--", "echo hi"], None);
        assert_eq!(status, Some(0), "{stderr}");
        let v: Value = serde_json::from_str(stdout.trim()).unwrap();
        assert_eq!(v, json!({"task_id": t.id, "command": "echo hi", "sent": true}));
    });
}

#[test]
fn s16_the_rpc_checks_the_source_and_the_params() {
    with_task!(sb, t, {
        for params in [
            json!({"selector": t.id, "command": "echo hi", "source": "other"}),
            json!({"selector": t.id, "command": "echo hi"}),
            json!({"selector": t.id, "source": "typed"}),
            json!({"selector": "no-such-task", "command": "echo hi", "source": "typed"}),
        ] {
            assert!(sb.rpc("task.run", &params).is_err(), "{params}");
        }
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
    });
}

#[test]
fn s17_two_words_after_the_dashes_are_a_usage_error_and_nothing_is_sent() {
    with_task!(sb, t, {
        let (status, stdout, stderr) = run(&sb, &["run", &t.id, "--yes", "--", "rm", "my file"], None);
        assert_eq!(status, Some(2), "{stdout} {stderr}");
        assert!(stdout.is_empty() && stderr.contains("ONE argument"), "{stdout} {stderr}");
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
    });
}

#[test]
fn s18_one_argument_reaches_the_pane_byte_for_byte() {
    with_task!(sb, t, {
        let command = r#"echo "a  b" '$HOME'"#;
        let (status, stdout, stderr) = run(&sb, &["run", &t.id, "--yes", "--", command], None);
        assert_eq!(status, Some(0), "{stdout} {stderr}");
        expect_paste(&sb, &t.name, command);
    });
}
