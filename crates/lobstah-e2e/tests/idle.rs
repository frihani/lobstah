//! Stage 26: the idle-session stop (SPEC 68.9 rules 3 to 7, 68.11, 68.13), run as child processes against the sandbox daemon.
//! The daemon runs with `LOBSTAH_IDLE_STOP_SECS=2`, so a test ages a task with a 3 second sleep. Hooks are sent by the test.
//! Every case returns early when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the Rust texts and UTC times differ by design.
//! An attached tmux client needs a terminal, so that rule is covered by the unit tests only.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

#[expect(dead_code, reason = "this stage starts its own daemon")]
mod common;

use lobstah_e2e::{Daemon, Output, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);
const WRAPPER: &str = "This is a scheduled reminder. If nothing meaningful has changed since it was set, reply briefly and stop -- do not go looking for new work.";
const PAST: &str = "2001-01-01T00:00:00Z";
const FOUND: &str = "idle after a reminder, session stopped; the task is still open";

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
        let $d = Daemon::start_idle_secs(&$sb, 2).unwrap();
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

fn wrapped(text: &str) -> String {
    format!("{WRAPPER}\n\n{text}")
}

fn remind(sb: &Sandbox, t: &Task, text: &str, due: &str, recur: &str) -> Value {
    let mut params = json!({"selector": t.id, "prompt": text, "due_at": due}); // no-mut: the rule is optional
    if !recur.is_empty() {
        params["recur"] = json!(recur);
    }
    sb.rpc("reminder.create", &params).unwrap()
}

fn maintain(sb: &Sandbox, args: &[&str]) -> Output {
    let mut all: Vec<&str> = std::iter::once("maintain").chain(args.iter().copied()).collect(); // no-mut: the default phases are appended
    if !args.contains(&"--phase") {
        all.extend(["--phase", "reminders", "--phase", "idle-sessions"]);
    }
    sb.cli(&all).unwrap()
}

fn age() {
    std::thread::sleep(Duration::from_secs(3));
}

fn alive(sb: &Sandbox, t: &Task) -> bool {
    sb.tmux(&["has-session", "-t", &t.session]).unwrap().status == Some(0)
}

/// Fires a reminder into the idle task and lets the fake Claude finish the turn it starts.
fn remind_and_finish(sb: &Sandbox, t: &Task, text: &str) {
    remind(sb, t, text, PAST, "");
    assert!(maintain(sb, &[]).stdout.starts_with(&format!("reminder delivered (inject): {text}")));
    prompt(sb, t, &wrapped(text));
    stop(sb, t);
    poll("WAITING", || (field(sb, &t.id, "turn") == "WAITING").then_some(()));
}

fn found(sb: &Sandbox, t: &Task) -> String {
    format!("{}: {FOUND}\n", field(sb, &t.id, "title"))
}

#[test]
fn i01_an_idle_reminder_session_is_stopped_once_and_the_task_stays_open() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind_and_finish(&sb, &t, "check the build");
        let o = maintain(&sb, &["--phase", "idle-sessions"]);
        assert_eq!(o.stdout, "no idle reminder sessions\n", "fresh activity is not idle");
        age();
        let dry = maintain(&sb, &["--phase", "idle-sessions", "--dry-run"]);
        assert_eq!(dry.stdout, format!("{}1 idle reminder session(s) stopped\nskipped\n", found(&sb, &t)));
        assert!(alive(&sb, &t));
        assert_eq!(field(&sb, &t.id, "runtime"), "LIVE");
        let o = maintain(&sb, &[]);
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        assert_eq!(o.stdout, format!("no reminders due\n{}1 idle reminder session(s) stopped\n", found(&sb, &t)));
        poll("the session to end", || (!alive(&sb, &t)).then_some(()));
        assert_eq!(
            (field(&sb, &t.id, "lifecycle").as_str(), field(&sb, &t.id, "runtime").as_str()),
            ("OPEN", "PAUSED")
        );
        assert_eq!(maintain(&sb, &["--phase", "idle-sessions"]).stdout, "no idle reminder sessions\n");
        let json = sb.rpc("reminder.stop_idle", &json!({})).unwrap();
        assert_eq!(json, json!({}));
    });
}

#[test]
fn i02_a_task_without_the_flag_is_never_stopped_even_when_old_and_idle() {
    with_task!(sb, d, t, {
        let _ = &d;
        prompt(&sb, &t, "typed work");
        stop(&sb, &t);
        poll("WAITING", || (field(&sb, &t.id, "turn") == "WAITING").then_some(()));
        age();
        assert_eq!(maintain(&sb, &["--phase", "idle-sessions"]).stdout, "no idle reminder sessions\n");
        assert!(alive(&sb, &t));
    });
}

#[test]
fn i03_a_typed_prompt_after_the_reminder_clears_the_flag() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind_and_finish(&sb, &t, "look at it");
        prompt(&sb, &t, "a person types here");
        stop(&sb, &t);
        poll("WAITING", || (field(&sb, &t.id, "turn") == "WAITING").then_some(()));
        age();
        assert_eq!(maintain(&sb, &["--phase", "idle-sessions"]).stdout, "no idle reminder sessions\n");
        assert!(alive(&sb, &t));
    });
}

#[test]
fn i04_a_working_session_is_not_stopped() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind(&sb, &t, "long job", PAST, "");
        maintain(&sb, &[]);
        prompt(&sb, &t, &wrapped("long job"));
        poll("WORKING", || (field(&sb, &t.id, "turn") == "WORKING").then_some(()));
        age();
        assert_eq!(maintain(&sb, &["--phase", "idle-sessions"]).stdout, "no idle reminder sessions\n");
        assert!(alive(&sb, &t));
    });
}

#[test]
fn i05_a_later_reminder_resumes_the_stopped_task() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind_and_finish(&sb, &t, "first");
        age();
        assert!(maintain(&sb, &["--phase", "idle-sessions"]).stdout.ends_with("1 idle reminder session(s) stopped\n"));
        poll("PAUSED", || (field(&sb, &t.id, "runtime") == "PAUSED").then_some(()));
        remind(&sb, &t, "second", PAST, "");
        assert!(
            maintain(&sb, &["--phase", "reminders"])
                .stdout
                .starts_with("reminder delivered (resume_then_inject): second")
        );
        poll("STARTING", || (field(&sb, &t.id, "runtime") == "STARTING").then_some(()));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    });
}
