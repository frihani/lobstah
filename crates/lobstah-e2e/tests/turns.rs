//! Stage 21: the turn record. Each prompt and reply lands in the `turns` table of the sandbox database.
//! The rows are read with `sqlite3 -readonly` on the sandbox database only. Every case runs in the sandbox.
//! The cases skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the Go original has another schema.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);
const CUT: usize = 65536;

macro_rules! with_sandbox {
    ($sb:ident, $d:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let _argv_log = $sb.install_fake_claude().unwrap();
        let $d = common::started(&$sb);
        let _ = &$d;
        $body
    }};
}

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
    session: String,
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

/// A task with a live session and no turn yet.
fn create(sb: &Sandbox, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let t = Task {
        id,
        runtime_id: r["runtime_id"].as_str().unwrap().to_owned(),
        sid,
        session: r["tmux_session"].as_str().unwrap().to_owned(),
    };
    let start =
        json!({"hook_event_name": "SessionStart", "session_id": t.sid, "transcript_path": "", "source": "startup"});
    hook(sb, &t, &start);
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    t
}

fn prompt(sb: &Sandbox, t: &Task, text: &str) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": text}));
}

fn stop(sb: &Sandbox, t: &Task, reply: &str) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": reply}));
}

/// A working task: one open turn.
fn working(sb: &Sandbox, name: &str, text: &str) -> Task {
    let t = create(sb, name);
    prompt(sb, &t, text);
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
    t
}

/// The sandbox database path, checked to lie inside the sandbox.
fn db(sb: &Sandbox) -> std::path::PathBuf {
    let db = sb.root().join("s").join("state.db");
    sb.assert_inside(&db).unwrap();
    db
}

/// The turn rows of a task, in order, read with `sqlite3 -readonly`.
fn rows(sb: &Sandbox, id: &str) -> Vec<Value> {
    let q = format!("SELECT state, prompt, reply, started_at, ended_at FROM turns WHERE task_id = '{id}' ORDER BY id");
    let o = std::process::Command::new("sqlite3").args(["-readonly", "-json"]).arg(db(sb)).arg(q).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let text = String::from_utf8_lossy(&o.stdout);
    if text.trim().is_empty() { vec![] } else { serde_json::from_str(&text).unwrap() }
}

fn states(sb: &Sandbox, id: &str) -> Vec<String> {
    rows(sb, id).iter().map(|r| r["state"].as_str().unwrap().to_owned()).collect()
}

fn db_dump(sb: &Sandbox) -> String {
    let o = std::process::Command::new("sqlite3").args(["-readonly"]).arg(db(sb)).arg(".dump").output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The `turns` rows of the dump of every task.
fn turn_lines(sb: &Sandbox) -> Vec<String> {
    db_dump(sb).lines().filter(|l| l.starts_with("INSERT INTO turns")).map(str::to_owned).collect()
}

fn daemon_logs(sb: &Sandbox) -> String {
    let mut all = String::new(); // no-mut: the text grows
    for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with("daemon") {
            all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    all
}

fn str_of<'a>(row: &'a Value, k: &str) -> &'a str {
    row[k].as_str().unwrap()
}

#[test]
fn h01_a_prompt_then_a_stop_gives_one_completed_row() {
    with_sandbox!(sb, _d, {
        let t = create(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug.");
        stop(&sb, &t, "The bug is fixed.");
        let r = rows(&sb, &t.id);
        assert_eq!(r.len(), 1);
        assert_eq!(str_of(&r[0], "state"), "COMPLETED");
        assert_eq!((str_of(&r[0], "prompt"), str_of(&r[0], "reply")), ("Fix the login bug.", "The bug is fixed."));
        let (start, end) = (str_of(&r[0], "started_at"), str_of(&r[0], "ended_at"));
        assert!(!start.is_empty() && !end.is_empty() && end >= start, "{start} {end}");
    });
}

#[test]
fn h02_a_second_turn_gives_a_second_row_in_order() {
    with_sandbox!(sb, _d, {
        let t = create(&sb, "proj");
        prompt(&sb, &t, "first");
        stop(&sb, &t, "one");
        prompt(&sb, &t, "second");
        stop(&sb, &t, "two");
        let r = rows(&sb, &t.id);
        assert_eq!(r.len(), 2);
        assert_eq!((str_of(&r[0], "prompt"), str_of(&r[0], "reply")), ("first", "one"));
        assert_eq!((str_of(&r[1], "prompt"), str_of(&r[1], "reply")), ("second", "two"));
        assert!(str_of(&r[1], "started_at") >= str_of(&r[0], "ended_at"));
    });
}

#[test]
fn h03_a_prompt_with_no_stop_stays_in_progress_with_an_empty_end() {
    with_sandbox!(sb, _d, {
        let t = working(&sb, "proj", "still going");
        let r = rows(&sb, &t.id);
        assert_eq!(r.len(), 1);
        assert_eq!(str_of(&r[0], "state"), "IN_PROGRESS");
        assert_eq!((str_of(&r[0], "ended_at"), str_of(&r[0], "reply")), ("", ""));
        assert!(!str_of(&r[0], "started_at").is_empty());
    });
}

#[test]
fn h04_esc_closes_the_open_turn_as_interrupted_with_no_reply() {
    with_sandbox!(sb, _d, {
        let t = working(&sb, "proj", "long job");
        let o = sb.cli_stopesc(&["esc", &t.id], None).unwrap();
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        poll("INTERRUPTED", || (states(&sb, &t.id) == ["INTERRUPTED"]).then_some(()));
        let r = rows(&sb, &t.id);
        assert_eq!((str_of(&r[0], "reply"), str_of(&r[0], "prompt")), ("", "long job"));
        assert!(!str_of(&r[0], "ended_at").is_empty());
    });
}

#[test]
fn h05_stop_on_a_working_task_closes_the_turn_as_interrupted() {
    with_sandbox!(sb, _d, {
        let t = working(&sb, "proj", "long job");
        let o = sb.cli_stopesc(&["stop", &t.id], None).unwrap();
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        assert_eq!(states(&sb, &t.id), ["INTERRUPTED"]);
        assert!(!str_of(&rows(&sb, &t.id)[0], "ended_at").is_empty());
    });
}

#[test]
fn h06_a_session_ended_on_the_socket_then_sync_closes_the_turn_as_interrupted() {
    with_sandbox!(sb, _d, {
        let t = working(&sb, "proj", "long job");
        assert_eq!(sb.tmux(&["kill-session", "-t", &t.session]).unwrap().status, Some(0));
        assert_eq!(sb.cli(&["sync"]).unwrap().status, Some(0));
        assert_eq!(states(&sb, &t.id), ["INTERRUPTED"]);
    });
}

#[test]
fn h07_a_restart_with_a_working_task_whose_session_is_gone_closes_the_turn() {
    with_sandbox!(sb, d, {
        let t = working(&sb, "proj", "long job");
        d.stop().unwrap();
        assert_eq!(sb.tmux(&["kill-session", "-t", &t.session]).unwrap().status, Some(0));
        let _again = Daemon::start(&sb).unwrap();
        poll("the boot check", || (states(&sb, &t.id) == ["INTERRUPTED"]).then_some(()));
        assert!(!str_of(&rows(&sb, &t.id)[0], "ended_at").is_empty());
    });
}

#[test]
fn h08_a_new_prompt_while_a_turn_is_open_closes_the_old_one_as_interrupted() {
    with_sandbox!(sb, _d, {
        let t = working(&sb, "proj", "old");
        prompt(&sb, &t, "new");
        let r = rows(&sb, &t.id);
        assert_eq!(states(&sb, &t.id), ["INTERRUPTED", "IN_PROGRESS"]);
        assert_eq!((str_of(&r[0], "prompt"), str_of(&r[0], "reply")), ("old", ""));
        assert!(!str_of(&r[0], "ended_at").is_empty() && str_of(&r[1], "ended_at").is_empty());
        assert_eq!(str_of(&r[1], "prompt"), "new");
    });
}

#[test]
fn h09_a_stop_with_no_open_turn_adds_no_row() {
    with_sandbox!(sb, _d, {
        let t = create(&sb, "proj");
        stop(&sb, &t, "nothing asked");
        assert!(rows(&sb, &t.id).is_empty());
        prompt(&sb, &t, "q");
        stop(&sb, &t, "a");
        stop(&sb, &t, "again");
        assert_eq!(states(&sb, &t.id), ["COMPLETED"]);
        assert_eq!(str_of(&rows(&sb, &t.id)[0], "reply"), "a");
    });
}

#[test]
fn h10_a_reply_over_the_limit_is_stored_cut_on_a_character_boundary() {
    with_sandbox!(sb, _d, {
        let t = create(&sb, "proj");
        prompt(&sb, &t, "q");
        // "a" first puts the limit inside a two byte character.
        stop(&sb, &t, &format!("a{}", "é".repeat(40000)));
        let reply = rows(&sb, &t.id)[0]["reply"].as_str().unwrap().to_owned();
        assert_eq!(reply.len(), CUT - 1);
        assert!(reply.starts_with('a') && reply[1..].chars().all(|c| c == 'é'));
    });
}

#[test]
fn h11_a_long_prompt_is_stored_up_to_the_limit() {
    with_sandbox!(sb, _d, {
        let t = create(&sb, "proj");
        prompt(&sb, &t, &format!("a{}", "é".repeat(40000)));
        let text = rows(&sb, &t.id)[0]["prompt"].as_str().unwrap().to_owned();
        assert_eq!(text.len(), CUT - 1);
        assert!(text.starts_with('a') && text[1..].chars().all(|c| c == 'é'));
        let ascii = create(&sb, "other");
        prompt(&sb, &ascii, &"b".repeat(CUT + 500));
        assert_eq!(str_of(&rows(&sb, &ascii.id)[0], "prompt").len(), CUT);
    });
}

#[test]
fn h12_delete_removes_the_turns_of_the_task_and_keeps_another_tasks_turns() {
    with_sandbox!(sb, _d, {
        let (a, b) = (create(&sb, "a"), create(&sb, "b"));
        for t in [&a, &b] {
            prompt(&sb, t, "q");
            stop(&sb, t, "r");
        }
        let kept = rows(&sb, &b.id);
        assert_eq!(rows(&sb, &a.id).len(), 1);
        assert_eq!(sb.cli(&["delete", "--yes", &a.id]).unwrap().status, Some(0));
        assert!(rows(&sb, &a.id).is_empty());
        assert_eq!(rows(&sb, &b.id), kept);
        assert!(!db_dump(&sb).contains(&a.id));
    });
}

#[test]
fn h13_the_delete_report_shows_the_real_turn_count() {
    with_sandbox!(sb, _d, {
        let t = create(&sb, "proj");
        for i in 0..3 {
            prompt(&sb, &t, &format!("q{i}"));
            stop(&sb, &t, "r");
        }
        let o = sb.cli(&["delete", &t.id]).unwrap();
        assert_eq!(o.status, Some(2), "{}{}", o.stdout, o.stderr);
        assert!(o.stdout.contains("  3 turn(s) of history, "), "{}", o.stdout);
        assert!(!o.stdout.contains("not counted"), "{}", o.stdout);
        assert_eq!(rows(&sb, &t.id).len(), 3);
    });
}

#[test]
fn h14_the_daemon_logs_hold_no_prompt_or_reply_text() {
    with_sandbox!(sb, d, {
        let t = create(&sb, "proj");
        prompt(&sb, &t, "PROMPTMARK-7f3a91 asked");
        stop(&sb, &t, "REPLYMARK-c25e08 answered");
        prompt(&sb, &t, "PROMPTMARK-7f3a91 again");
        // Read while the daemon runs: a read-only reader may not see an open write-ahead log after a stop.
        assert!(db_dump(&sb).contains("REPLYMARK-c25e08"), "the marker was never stored");
        d.stop().unwrap();
        let logs = daemon_logs(&sb);
        assert!(!logs.contains("PROMPTMARK") && !logs.contains("REPLYMARK"), "a log holds turn text");
    });
}

#[test]
fn h15_a_hook_event_for_an_unknown_task_records_nothing() {
    with_sandbox!(sb, _d, {
        let t = create(&sb, "proj");
        prompt(&sb, &t, "real");
        let before = turn_lines(&sb);
        let ghost = Task {
            id: "0b9e5a52-6f1c-4c0e-8d52-5a3f6a1c9d11".into(),
            sid: "none".into(),
            runtime_id: "no-such-runtime".into(),
            ..t
        };
        let p = json!({"hook_event_name": "UserPromptSubmit", "session_id": ghost.sid, "prompt": "GHOSTMARK"});
        let _ = sb.hook(&ghost.id, &ghost.runtime_id, &p).unwrap();
        let s = json!({"hook_event_name": "Stop", "session_id": ghost.sid, "last_assistant_message": "GHOSTMARK"});
        let _ = sb.hook(&ghost.id, &ghost.runtime_id, &s).unwrap();
        assert!(!db_dump(&sb).contains("GHOSTMARK"));
        assert_eq!(turn_lines(&sb), before);
        assert_eq!(before.len(), 1);
    });
}

#[test]
fn h16_turn_rows_are_equal_before_and_after_a_daemon_restart() {
    with_sandbox!(sb, d, {
        let t = create(&sb, "proj");
        prompt(&sb, &t, "one");
        stop(&sb, &t, "done one");
        prompt(&sb, &t, "two");
        let before = rows(&sb, &t.id);
        assert_eq!(before.len(), 2);
        d.stop().unwrap();
        let _again = Daemon::start(&sb).unwrap();
        assert_eq!(rows(&sb, &t.id), before);
    });
}

#[test]
fn h17_a_secret_in_a_prompt_or_reply_is_stored_as_received() {
    with_sandbox!(sb, _d, {
        const KEY: &str = "AKIAABCDEFGHIJKLMNOP";
        let t = create(&sb, "proj");
        // The first prompt names the task, so the secret goes in the second turn.
        prompt(&sb, &t, "hello");
        stop(&sb, &t, "hi");
        prompt(&sb, &t, &format!("key {KEY} end"));
        let r = rows(&sb, &t.id);
        assert_eq!(str_of(&r[1], "prompt"), format!("key {KEY} end"));
        stop(&sb, &t, &format!("saw key {KEY} too"));
        assert_eq!(str_of(&rows(&sb, &t.id)[1], "reply"), format!("saw key {KEY} too"));
        assert!(turn_lines(&sb).concat().contains(KEY), "the secret is not in the turns rows");
        assert!(!daemon_logs(&sb).contains(KEY), "the secret is in a daemon log");
    });
}
