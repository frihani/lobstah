//! Stage 13: the run offer. A `Stop` hook carries Claude's last reply. The daemon keeps the newest 10 per task.
//! `lobstah run --list` prints the `! command` lines found in them. `run` without `--list` is stage 15 (`tests/runsend.rs`).
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the original has no `run --list`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, DoctorOpts, Sandbox};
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
        let _argv_log = $sb.install_fake_claude().unwrap();
        let $d = common::started(&$sb);
        let $t = started(&$sb, "proj");
        $body
    }};
}

struct Task {
    id: String,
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

fn started(sb: &Sandbox, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let t = Task { id, runtime_id: r["runtime_id"].as_str().unwrap().to_owned(), sid };
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    t
}

/// Sends one `Stop` with a reply. The hook returns after the daemon answered, so the reply is stored by then.
fn stop(sb: &Sandbox, t: &Task, reply: &str) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": reply}));
}

/// `cli_run` is the one harness call that may start `run`. Every case skips for the original.
fn out_of(sb: &Sandbox, args: &[&str]) -> (Option<i32>, String, String) {
    let o = sb.cli_run(args, &[]).unwrap();
    (o.status, o.stdout, o.stderr)
}

fn list_out(sb: &Sandbox, args: &[&str]) -> (Option<i32>, String, String) {
    let o = sb.cli(args).unwrap();
    (o.status, o.stdout, o.stderr)
}

fn list(sb: &Sandbox, t: &Task, extra: &[&str]) -> Vec<String> {
    let mut args = vec!["run", "--list", t.id.as_str()]; // no-mut: the extra flags are appended
    args.extend_from_slice(extra);
    let (status, stdout, stderr) = out_of(sb, &args);
    assert_eq!(status, Some(0), "{stdout} {stderr}");
    stdout.lines().map(str::to_owned).collect()
}

#[test]
fn r01_no_replies_gives_an_empty_list() {
    with_task!(sb, _d, t, {
        assert!(list(&sb, &t, &[]).is_empty());
        let (status, stdout, _) = out_of(&sb, &["run", "--list", &t.id, "--json"]);
        assert_eq!((status, stdout.trim()), (Some(0), "[]"));
    });
}

#[test]
fn r02_a_stop_with_a_bang_line_lists_the_command() {
    with_task!(sb, _d, t, {
        hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "Fix it."}));
        poll("WORKING", || (field(&sb, &t.id, "turn") == "WORKING").then_some(()));
        stop(&sb, &t, "Run this:\n\n! make test\n\nThen tell me.");
        assert_eq!(list(&sb, &t, &[]), ["make test"]);
        assert_eq!(field(&sb, &t.id, "turn"), "WAITING");
    });
}

#[test]
fn r03_three_replies_list_newest_first_and_keep_the_order_inside_a_reply() {
    with_task!(sb, _d, t, {
        stop(&sb, &t, "! one\n! two");
        stop(&sb, &t, "! three");
        stop(&sb, &t, "! four\n! five");
        assert_eq!(list(&sb, &t, &[]), ["four", "five", "three"]);
    });
}

#[test]
fn r04_an_exact_repeat_is_listed_once_at_its_newest_place() {
    with_task!(sb, _d, t, {
        stop(&sb, &t, "! make test\n! ls");
        stop(&sb, &t, "! pwd");
        stop(&sb, &t, "! make test\n! make test");
        assert_eq!(list(&sb, &t, &[]), ["make test", "pwd", "ls"]);
        stop(&sb, &t, "! make  test");
        assert_eq!(list(&sb, &t, &["--limit", "10"]), ["make  test", "make test", "pwd", "ls"]);
    });
}

#[test]
fn r05_the_default_limit_is_3_and_limit_raises_it_to_10_at_most() {
    with_task!(sb, _d, t, {
        let all: Vec<String> = (0..12).map(|n| format!("! c{n}")).collect();
        stop(&sb, &t, &all.join("\n"));
        assert_eq!(list(&sb, &t, &[]), ["c0", "c1", "c2"]);
        assert_eq!(list(&sb, &t, &["--limit", "5"]).len(), 5);
        assert_eq!(list(&sb, &t, &["--limit", "10"]).len(), 10);
        for bad in ["0", "11"] {
            let (status, _, stderr) = out_of(&sb, &["run", "--list", &t.id, "--limit", bad]);
            assert_eq!(status, Some(1), "{bad} {stderr}");
            assert!(stderr.contains("limit"), "{stderr}");
        }
    });
}

#[test]
fn r06_eleven_replies_keep_only_ten() {
    with_task!(sb, _d, t, {
        for n in 0..11 {
            stop(&sb, &t, &format!("! cmd{n}"));
        }
        let got = list(&sb, &t, &["--limit", "10"]);
        assert_eq!(got.len(), 10);
        assert_eq!((got[0].as_str(), got[9].as_str()), ("cmd10", "cmd1"));
        assert!(!got.iter().any(|c| c == "cmd0"));
    });
}

#[test]
fn r07_a_list_item_and_a_fenced_block_count_a_quote_does_not() {
    with_task!(sb, _d, t, {
        stop(&sb, &t, "1. `! one`\n- ! two\n> ! three\n\n```sh\n! four\n```");
        assert_eq!(list(&sb, &t, &["--limit", "10"]), ["one", "two", "four"]);
    });
}

#[test]
fn r08_prose_with_a_bang_and_an_image_do_not_count() {
    with_task!(sb, _d, t, {
        stop(&sb, &t, "Run it! now\n![img](x)\n!important\n!= 3\nlook ! here");
        assert!(list(&sb, &t, &[]).is_empty());
    });
}

#[test]
fn r09_a_stop_from_another_session_stores_nothing() {
    with_task!(sb, _d, t, {
        let other = Task {
            id: t.id.clone(),
            runtime_id: t.runtime_id.clone(),
            sid: "11111111-2222-4333-8444-555555555555".to_owned(),
        };
        stop(&sb, &other, "! stranger");
        hook(
            &sb,
            &t,
            &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "last_assistant_message": "! start"}),
        );
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "  \n"}));
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid}));
        assert!(list(&sb, &t, &[]).is_empty());
    });
}

/// The marker is in the database file, and that is expected: the daemon stores the whole reply there.
/// The test does not scan the database. It scans every output a user can reach and the daemon logs.
#[test]
fn r10_reply_text_outside_a_bang_line_appears_in_no_output_and_no_log() {
    with_task!(sb, d, t, {
        let marker = "MARKER-7f3a9c1e-private-text";
        stop(&sb, &t, &format!("{marker} intro\n! make test\nsee {marker} again"));
        // no-mut: the doctor and RPC results are added below
        let mut seen = vec![
            out_of(&sb, &["run", "--list", &t.id, "--limit", "10"]),
            out_of(&sb, &["run", "--list", &t.id, "--json"]),
            list_out(&sb, &["list"]),
            list_out(&sb, &["list", "--json", "--all"]),
        ];
        let doc = sb.doctor(&["doctor", "--json"], &DoctorOpts::default()).unwrap();
        seen.push((doc.status, doc.stdout, doc.stderr));
        seen.push((None, sb.rpc("task.get", &json!({"selector": t.id})).unwrap().to_string(), String::new()));
        for (_, stdout, stderr) in &seen {
            assert!(!stdout.contains(marker) && !stderr.contains(marker), "{stdout} {stderr}");
        }
        assert_eq!(list(&sb, &t, &[]), ["make test"]);
        d.stop().unwrap();
        let mut logs = 0; // no-mut: counts the log files read
        for entry in std::fs::read_dir(sb.root()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("daemon") && (name.ends_with(".out") || name.ends_with(".err")) {
                logs += 1;
                assert!(!std::fs::read_to_string(entry.path()).unwrap().contains(marker), "{name}");
            }
        }
        assert!(logs >= 2, "the daemon logs were not found");
    });
}

#[test]
fn r11_the_replies_survive_a_daemon_restart() {
    with_task!(sb, d, t, {
        stop(&sb, &t, "! before restart");
        d.stop().unwrap();
        let _again = Daemon::start(&sb).unwrap();
        assert_eq!(list(&sb, &t, &[]), ["before restart"]);
    });
}

#[test]
fn r12_run_list_uses_the_task_of_the_terminal() {
    with_task!(sb, _d, t, {
        stop(&sb, &t, "! from env");
        let env = [("LOBSTAH_TASK_ID", t.id)];
        let o = sb.cli_run(&["run", "--list"], &env).unwrap();
        assert_eq!((o.status, o.stdout.trim()), (Some(0), "from env"), "{}", o.stderr);
        let bare = sb.cli_run(&["run", "--list"], &[]).unwrap();
        assert_eq!(bare.status, Some(2), "{}", bare.stderr);
        assert!(bare.stderr.contains("LOBSTAH_TASK_ID"), "{}", bare.stderr);
    });
}

#[test]
fn r13_run_without_a_terminal_and_without_yes_sends_nothing_and_exits_with_a_usage_code() {
    with_task!(sb, _d, t, {
        let marker = sb.root().join("ran-marker");
        let touch = format!("touch {}", marker.display());
        let (status, stdout, stderr) = out_of(&sb, &["run", "--", "sh", "-c", &touch]);
        assert_eq!(status, Some(2), "{stdout} {stderr}");
        assert!(stderr.contains("--yes"), "{stderr}");
        let (status, _, _) = out_of(&sb, &["run", &t.id, "--", "echo", "hi"]);
        assert_eq!(status, Some(2));
        assert!(!marker.exists());
        let (status, _, _) = out_of(&sb, &["run"]);
        assert_eq!(status, Some(2));
    });
}

#[test]
fn r14_a_slash_command_first_prompt_names_nothing_and_the_next_prompt_does() {
    with_task!(sb, _d, t, {
        let first = |text: &str| {
            hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": text}));
        };
        first("/retitle foo");
        assert_eq!(field(&sb, &t.id, "title"), "proj");
        assert!(field(&sb, &t.id, "slug").starts_with("proj"));
        first("/clear");
        assert_eq!(field(&sb, &t.id, "title"), "proj");
        first("Fix the login bug. Then more.");
        assert_eq!(field(&sb, &t.id, "title"), "Fix the login bug.");
    });
}

#[test]
fn r15_a_path_first_prompt_still_names_the_task() {
    with_task!(sb, _d, t, {
        hook(
            &sb,
            &t,
            &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "/home/dev/x is broken"}),
        );
        assert_eq!(field(&sb, &t.id, "title"), "/home/dev/x is broken");
    });
}

#[test]
fn r16_json_entries_have_an_id_and_the_command_and_a_long_reply_is_cut() {
    with_task!(sb, _d, t, {
        let filler = "x".repeat(70_000);
        stop(&sb, &t, &format!("! early\n{filler}\n! late"));
        let (status, stdout, _) = out_of(&sb, &["run", "--list", &t.id, "--json"]);
        assert_eq!(status, Some(0));
        let got: Value = serde_json::from_str(stdout.trim()).unwrap();
        assert_eq!(got, json!([{"id": "1", "command": "early"}]));
        let e = sb.rpc("task.commands", &json!({"selector": "nothing-matches-this"})).unwrap_err();
        assert_eq!(e.code, "TASK_NOT_FOUND", "{}", e.message);
    });
}
