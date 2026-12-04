//! Stage 8: `lobstah new`, which creates a task from a terminal through `task.create`.
//! The harness has no terminal, so every case runs with output to a file. Then `new` never attaches.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);
const OWNED: [&str; 24] = [
    "--session-id",
    "--resume",
    "-r",
    "--continue",
    "-c",
    "--fork-session",
    "--settings",
    "-p",
    "--print",
    "--bare",
    "--safe-mode",
    "--no-session-persistence",
    "--from-pr",
    "--teleport",
    "--bg",
    "--background",
    "--cloud",
    "--environment",
    "--desktop",
    "--output-format",
    "--input-format",
    "-w",
    "--worktree",
    "--tmux",
];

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

fn setup() -> Option<(Sandbox, PathBuf)> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return None;
    }
    let sb = common::sandbox(&bin);
    let log = sb.install_fake_claude().unwrap();
    Some((sb, log))
}

fn tasks(sb: &Sandbox) -> Vec<Value> {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    r["tasks"].as_array().unwrap().clone()
}

fn only_task(sb: &Sandbox) -> Value {
    let all = tasks(sb);
    assert_eq!(all.len(), 1, "{all:?}");
    all[0].clone()
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    let t = tasks(sb).into_iter().find(|t| t["id"] == id).unwrap();
    t[k].as_str().unwrap_or_default().to_owned()
}

fn wait_field(sb: &Sandbox, id: &str, k: &str, want: &str) {
    poll(&format!("{k}={want}"), || (field(sb, id, k) == want).then_some(()));
}

/// Every launch the fake claude logged, one list of arguments each.
fn launches(log: &Path) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    // A block counts only once its closing `---` line is written.
    let blocks: Vec<&str> = text.split("---\n").collect();
    let complete = blocks.len().saturating_sub(1);
    blocks.iter().take(complete).map(|c| c.lines().map(str::to_owned).collect()).collect()
}

fn wait_launches(log: &Path, n: usize) -> Vec<Vec<String>> {
    poll(&format!("{n} launches"), || Some(launches(log)).filter(|l| l.len() >= n))
}

fn arg_after<'a>(launch: &'a [String], flag: &str) -> Option<&'a str> {
    let at = launch.iter().position(|w| w == flag)?;
    launch.get(at + 1).map(String::as_str)
}

fn has_session(sb: &Sandbox, name: &str) -> bool {
    sb.tmux(&["has-session", "-t", name]).unwrap().status == Some(0)
}

/// Run `new --no-attach` with the given extra arguments and return the one stdout line.
fn new_task(sb: &Sandbox, extra: &[&str]) -> String {
    let args: Vec<&str> = ["new", "--no-attach"].iter().chain(extra).copied().collect();
    let o = sb.cli(&args).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert_eq!(o.stderr, "");
    assert_eq!(o.stdout.lines().count(), 1, "{}", o.stdout);
    o.stdout
}

/// The task started and the fake claude logged one launch.
fn assert_started(sb: &Sandbox, log: &Path, id: &str) -> Vec<String> {
    let first = wait_launches(log, 1).remove(0);
    assert!(arg_after(&first, "--session-id").is_some(), "{first:?}");
    assert!(arg_after(&first, "--settings").is_some(), "{first:?}");
    assert!(has_session(sb, &field(sb, id, "tmux_session")));
    first
}

/// Nothing was created: no task, no launch and no session.
fn assert_nothing_created(sb: &Sandbox, log: &Path) {
    assert!(tasks(sb).is_empty(), "{:?}", tasks(sb));
    std::thread::sleep(Duration::from_millis(500));
    assert!(launches(log).is_empty(), "{:?}", launches(log));
    let listed = sb.tmux(&["list-sessions"]).unwrap();
    assert!(listed.status != Some(0) || !listed.stdout.contains("lb-"), "{}", listed.stdout);
}

/// Send a hook as the task's current runtime. The attach call on a started task only returns its runtime id.
fn send_hook(sb: &Sandbox, t: &Value, payload: &Value) {
    let id = t["id"].as_str().unwrap();
    let runtime = sb.rpc("task.attach", &json!({"selector": id})).unwrap()["runtime_id"].as_str().unwrap().to_owned();
    assert_eq!(sb.hook(id, &runtime, payload).unwrap(), Some(0));
}

#[test]
fn c01_new_creates_an_open_desktop_task_in_the_current_directory_and_prints_one_line() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let line = new_task(&sb, &[]);
    let t = only_task(&sb);
    assert_eq!(line, format!("{}  {}\n", t["short_id"].as_str().unwrap(), t["title"].as_str().unwrap()));
    assert_eq!(t["origin"], "desktop", "{t}");
    assert_eq!(t["lifecycle"], "OPEN", "{t}");
    assert_eq!(t["root_cwd"], sb.root().join("w").to_string_lossy().as_ref(), "{t}");
    assert_eq!(t["title"], "w", "{t}");
    assert_started(&sb, &log, t["id"].as_str().unwrap());
}

#[test]
fn c02_the_runtime_is_starting_then_live_after_the_session_start_hook() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    new_task(&sb, &[]);
    let t = only_task(&sb);
    let id = t["id"].as_str().unwrap();
    assert_eq!(t["runtime"], "STARTING", "{t}");
    let first = assert_started(&sb, &log, id);
    assert_eq!(field(&sb, id, "runtime"), "STARTING");
    let sid = arg_after(&first, "--session-id").unwrap();
    let p = json!({"hook_event_name": "SessionStart", "session_id": sid, "cwd": t["root_cwd"],
        "transcript_path": "", "source": "startup"});
    send_hook(&sb, &t, &p);
    wait_field(&sb, id, "runtime", "LIVE");
    assert_eq!(field(&sb, id, "claude_session_id"), sid);
}

#[test]
fn c03_the_claude_arguments_after_the_separator_reach_claude_after_the_session_id() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    new_task(&sb, &["--", "--model", "opus", "--effort=low", "--add-dir", "/x"]);
    let first = wait_launches(&log, 1).remove(0);
    let want = ["--model", "opus", "--effort=low", "--add-dir", "/x"].map(str::to_owned);
    assert!(first.ends_with(&want), "{first:?}");
    assert_eq!(first.iter().filter(|w| *w == "--session-id").count(), 1, "{first:?}");
    assert_eq!(first.iter().filter(|w| *w == "--settings").count(), 1, "{first:?}");
}

#[test]
fn c04_every_flag_that_lobstah_owns_is_refused_and_leaves_no_task() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    for flag in OWNED {
        for args in [vec!["new", "--no-attach", "--", flag], vec!["new", "--no-attach", "--", "--model", "opus", flag]]
        {
            let o = sb.cli(&args).unwrap();
            assert_ne!(o.status, Some(0), "{args:?}");
            assert_eq!(o.stdout, "", "{args:?}");
            assert_eq!(o.stderr.lines().count(), 1, "{args:?} {}", o.stderr);
            assert!(o.stderr.contains(flag), "{args:?} {}", o.stderr);
        }
    }
    let joined = sb.cli(&["new", "--no-attach", "--", "--resume=abc"]).unwrap();
    assert_ne!(joined.status, Some(0));
    assert!(joined.stderr.contains("--resume"), "{}", joined.stderr);
    assert_nothing_created(&sb, &log);
}

#[test]
fn c05_the_daemon_refuses_an_owned_flag_in_a_raw_create_too() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let cwd = sb.root().join("w");
    for flag in ["--resume", "--session-id", "-p"] {
        let p = json!({"origin": "desktop", "cwd": cwd.to_string_lossy(), "launch_args": [flag, "x"]});
        let e = sb.rpc("task.create", &p).unwrap_err();
        assert_eq!(e.code, "INVALID_REQUEST", "{flag}: {}", e.message);
        assert!(e.message.contains(&format!("`{flag}`")), "{flag}: {}", e.message);
    }
    assert_nothing_created(&sb, &log);
}

#[test]
fn c06_without_a_daemon_new_exits_1_with_one_line_that_names_setup() {
    let Some((sb, log)) = setup() else { return };
    let d = common::started(&sb);
    d.stop().unwrap();
    let o = sb.cli_free(&["new", "--no-attach"], &[]).unwrap();
    assert_eq!(o.status, Some(1), "{} {}", o.stdout, o.stderr);
    assert_eq!(o.stdout, "");
    assert_eq!(o.stderr.lines().count(), 1, "{}", o.stderr);
    assert!(o.stderr.contains("lobstah setup"), "{}", o.stderr);
    assert!(!sb.socket().exists() || sb.rpc("daemon.ping", &json!({})).is_err());
    assert!(launches(&log).is_empty());
}

#[test]
fn c07_new_does_not_start_a_daemon() {
    let Some((sb, _log)) = setup() else { return };
    let o = sb.cli_free(&["new", "--no-attach"], &[]).unwrap();
    assert_eq!(o.status, Some(1), "{} {}", o.stdout, o.stderr);
    assert!(o.stderr.contains("lobstah setup"), "{}", o.stderr);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!sb.socket().exists(), "the command started a daemon");
}

#[test]
fn c08_a_managed_session_refuses_new_with_one_line() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let id = "00000000-0000-4000-8000-000000000001".to_owned();
    for extra in [("LOBSTAH_TASK_ID", id.clone()), ("LOBSTAH_RUNTIME_ID", id)] {
        let o = sb.cli_free(&["new", "--no-attach"], std::slice::from_ref(&extra)).unwrap();
        assert_ne!(o.status, Some(0), "{extra:?}");
        assert_eq!(o.stdout, "");
        assert_eq!(o.stderr.lines().count(), 1, "{}", o.stderr);
        assert!(o.stderr.contains("nested sessions are not allowed"), "{}", o.stderr);
    }
    assert_nothing_created(&sb, &log);
}

#[test]
fn c09_cwd_names_the_directory_and_the_title_follows_it() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let dir = sb.root().join("w").join("My Project");
    std::fs::create_dir_all(&dir).unwrap();
    new_task(&sb, &["--cwd", dir.to_str().unwrap()]);
    let t = only_task(&sb);
    assert_eq!(t["root_cwd"], dir.to_string_lossy().as_ref(), "{t}");
    assert_eq!(t["title"], "My Project", "{t}");
    assert_started(&sb, &log, t["id"].as_str().unwrap());
}

#[test]
fn c10_a_relative_cwd_is_resolved_against_the_current_directory() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let dir = sb.root().join("w").join("sub");
    std::fs::create_dir_all(&dir).unwrap();
    new_task(&sb, &["--cwd", "sub/../sub"]);
    assert_eq!(only_task(&sb)["root_cwd"], dir.to_string_lossy().as_ref());
}

#[test]
fn c11_a_cwd_that_is_missing_or_a_file_is_refused_and_leaves_no_task() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let file = sb.root().join("w").join("a-file");
    std::fs::write(&file, "x").unwrap();
    let missing = sb.root().join("w").join("missing");
    for bad in [missing.to_str().unwrap(), file.to_str().unwrap(), "nope"] {
        let o = sb.cli(&["new", "--no-attach", "--cwd", bad]).unwrap();
        assert_ne!(o.status, Some(0), "{bad}");
        assert_eq!(o.stdout, "");
        assert_eq!(o.stderr.lines().count(), 1, "{}", o.stderr);
        assert!(o.stderr.contains("--cwd"), "{}", o.stderr);
    }
    assert_nothing_created(&sb, &log);
}

#[test]
fn c12_json_prints_the_task_object_that_list_json_shows() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let out = new_task(&sb, &["--json"]);
    let made: Value = serde_json::from_str(&out).unwrap();
    let listed = sb.cli(&["list", "--json"]).unwrap();
    let all: Value = serde_json::from_str(&listed.stdout).unwrap();
    let element = &all.as_array().unwrap()[0];
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(keys(&made), keys(element));
    for k in ["id", "short_id", "title", "slug", "origin", "lifecycle", "root_cwd", "claude_session_id", "tmux_session"]
    {
        assert_eq!(made[k], element[k], "{k}");
    }
    assert_eq!(made["origin"], "desktop");
}

#[test]
fn c13_launch_arguments_of_a_new_task_replay_on_a_later_resume() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    new_task(&sb, &["--", "--effort", "low"]);
    let t = only_task(&sb);
    let id = t["id"].as_str().unwrap();
    let first = assert_started(&sb, &log, id);
    let sid = arg_after(&first, "--session-id").unwrap().to_owned();
    let p = json!({"hook_event_name": "SessionStart", "session_id": sid, "cwd": t["root_cwd"],
        "transcript_path": "", "source": "startup"});
    send_hook(&sb, &t, &p);
    wait_field(&sb, id, "runtime", "LIVE");
    sb.rpc("task.stop", &json!({"selector": id})).unwrap();
    wait_field(&sb, id, "runtime", "PAUSED");
    poll("the session to end", || (!has_session(&sb, &field(&sb, id, "tmux_session"))).then_some(()));
    let r = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    assert_eq!(r["resumed"], true, "{r}");
    let all = wait_launches(&log, 2);
    assert_eq!(arg_after(&all[1], "--resume"), Some(sid.as_str()), "{:?}", all[1]);
    assert!(!all[1].iter().any(|w| w == "--session-id"), "{:?}", all[1]);
    assert!(all[1].ends_with(&["--effort".to_owned(), "low".to_owned()]), "{:?}", all[1]);
}

#[test]
fn c14_a_bare_command_without_a_terminal_prints_help_and_creates_nothing() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let o = sb.cli(&[]).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    assert!(o.stdout.contains("Usage:") && o.stdout.contains("new"), "{}", o.stdout);
    assert_eq!(o.stderr, "");
    assert_nothing_created(&sb, &log);
}

#[test]
fn c15_new_help_lists_its_flags() {
    let Some((sb, _log)) = setup() else { return };
    let o = sb.cli_free(&["help", "new"], &[]).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    for want in ["--no-attach", "--cwd", "--json"] {
        assert!(o.stdout.contains(want), "{want}: {}", o.stdout);
    }
}

#[test]
fn c16_two_new_tasks_in_one_directory_get_separate_sessions() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    new_task(&sb, &[]);
    new_task(&sb, &[]);
    let all = tasks(&sb);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_ne!(all[0]["tmux_session"], all[1]["tmux_session"], "{all:?}");
    let launched = wait_launches(&log, 2);
    assert_ne!(arg_after(&launched[0], "--session-id"), arg_after(&launched[1], "--session-id"));
}
