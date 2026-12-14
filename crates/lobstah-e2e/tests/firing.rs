//! Stage 25: reminder firing and `lobstah maintain` (SPEC 68.8 to 68.13), run as child processes against the sandbox daemon.
//! The fake claude records what its pane receives. Hooks are sent by the test. Every case returns early when
//! `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the Go original has reminders, but the Rust texts and UTC times differ by design.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Output, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);
const WRAPPER: &str = "This is a scheduled reminder. If nothing meaningful has changed since it was set, reply briefly and stop -- do not go looking for new work.";
const PAST: &str = "2001-01-01T00:00:00Z";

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

fn work(sb: &Sandbox, t: &Task) {
    prompt(sb, t, "start");
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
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

fn listed(sb: &Sandbox, all: bool) -> Vec<Value> {
    let r = sb.rpc("reminder.list", &json!({"all": all})).unwrap();
    r["reminders"].as_array().cloned().unwrap_or_default()
}

fn wake(sb: &Sandbox, t: &Task) {
    poll("the fake claude", || (field(sb, &t.id, "runtime") == "STARTING").then_some(()));
    poll("the pane", || fake_up(sb, t).then_some(()));
    hook(sb, t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "resume"}));
}

#[test]
fn f01_a_due_reminder_for_an_idle_task_reaches_the_pane_and_is_listed_as_fired() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind(&sb, &t, "check the build", PAST, "");
        let o = maintain(&sb, &[]);
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        assert_eq!(
            o.stdout,
            "reminder delivered (inject): check the build\n1 reminder(s) delivered, 0 need recovery\nno idle reminder sessions\n"
        );
        wait_pane(&sb, &t, &pasted(&wrapped("check the build")));
        let fired = listed(&sb, true);
        assert_eq!((fired[0]["fired_via"].as_str(), fired[0]["fired_at"].is_string()), (Some("inject"), true));
        assert!(listed(&sb, false).is_empty());
    });
}

#[test]
fn f02_a_reminder_for_a_working_task_queues_and_the_stop_hook_delivers_it() {
    with_task!(sb, d, t, {
        let _ = &d;
        work(&sb, &t);
        remind(&sb, &t, "later", PAST, "");
        assert!(maintain(&sb, &[]).stdout.starts_with("reminder delivered (queue): later"));
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
        stop(&sb, &t);
        wait_pane(&sb, &t, &pasted(&wrapped("later")));
    });
}

#[test]
fn f03_a_reminder_for_a_stopped_task_resumes_it_and_the_prompt_arrives_once() {
    with_task!(sb, d, t, {
        let _ = &d;
        sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
        poll("PAUSED", || (field(&sb, &t.id, "runtime") == "PAUSED").then_some(()));
        remind(&sb, &t, "wake up", PAST, "");
        assert!(maintain(&sb, &["--dry-run"]).stdout.contains("(resume_then_inject): wake up"));
        assert_eq!(field(&sb, &t.id, "runtime"), "PAUSED");
        assert!(maintain(&sb, &[]).stdout.starts_with("reminder delivered (resume_then_inject): wake up"));
        wake(&sb, &t);
        wait_pane(&sb, &t, &pasted(&wrapped("wake up")));
        hook(&sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "resume"}));
        settle();
        assert_eq!(
            String::from_utf8_lossy(&sb.pane_input(&t.name)),
            String::from_utf8_lossy(&pasted(&wrapped("wake up")))
        );
        assert_eq!(maintain(&sb, &[]).stdout, "no reminders due\nno idle reminder sessions\n");
    });
}

#[test]
fn f04_a_reminder_for_a_done_task_reopens_it() {
    with_task!(sb, d, t, {
        let _ = &d;
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
        remind(&sb, &t, "again", PAST, "");
        assert!(maintain(&sb, &[]).stdout.starts_with("reminder delivered (resume_then_inject): again"));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
        wake(&sb, &t);
        wait_pane(&sb, &t, &pasted(&wrapped("again")));
    });
}

#[test]
fn f05_a_reminder_that_is_not_due_stays_pending() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind(&sb, &t, "soon", "2999-01-01T00:00:00Z", "");
        assert_eq!(maintain(&sb, &[]).stdout, "no reminders due\nno idle reminder sessions\n");
        settle();
        assert!(sb.pane_input(&t.name).is_empty());
        assert_eq!(listed(&sb, false).len(), 1);
    });
}

#[test]
fn f06_a_dry_run_changes_nothing() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind(&sb, &t, "dry", PAST, "daily:09:00");
        let before = listed(&sb, true);
        let o = maintain(&sb, &["--dry-run"]);
        assert_eq!(
            o.stdout,
            "reminder delivered (inject): dry\n1 reminder(s) delivered, 0 need recovery\nskipped\nno idle reminder sessions\nskipped\n"
        );
        settle();
        assert_eq!((listed(&sb, true), sb.pane_input(&t.name).is_empty()), (before, true));
    });
}

#[test]
fn f07_a_repeating_reminder_leaves_one_pending_successor_after_its_own_due_time() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind(&sb, &t, "daily", "2001-01-01T09:00:00Z", "daily:09:00");
        maintain(&sb, &[]);
        let pending = listed(&sb, false);
        assert_eq!(pending.len(), 1);
        assert_eq!(
            (pending[0]["due_at"].as_str(), pending[0]["recur"].as_str()),
            (Some("2001-01-02T09:00:00Z"), Some("daily:09:00"))
        );
        assert_eq!(pending[0]["prompt"], "daily");
    });
}

#[test]
fn f08_two_runs_in_a_row_deliver_once() {
    with_task!(sb, d, t, {
        let _ = &d;
        remind(&sb, &t, "once", PAST, "");
        maintain(&sb, &[]);
        assert_eq!(maintain(&sb, &[]).stdout, "no reminders due\nno idle reminder sessions\n");
        wait_pane(&sb, &t, &pasted(&wrapped("once")));
    });
}

#[test]
fn f09_the_phase_flags_and_the_json_output() {
    with_task!(sb, d, t, {
        let _ = &d;
        // The links phase is built now. The line ends with a run time, so only its fixed part is pinned.
        let links = maintain(&sb, &["--phase", "links"]).stdout;
        assert!(links.starts_with("links: 0 references across 0 resolvable targets, 0 dangling ("), "{links}");
        assert_eq!(links.lines().count(), 1, "{links}");
        assert_eq!(maintain(&sb, &["--phase", "reminders"]).stdout, "no reminders due\n");
        assert_eq!(maintain(&sb, &["--phase", "bogus"]).status, Some(1));
        remind(&sb, &t, "j", PAST, "");
        let v: Value = serde_json::from_str(&maintain(&sb, &["--json"]).stdout).unwrap();
        assert_eq!(
            (v["dry_run"].as_bool(), v["phases"]["reminders"]["fired"][0]["fired_via"].as_str()),
            (Some(false), Some("inject"))
        );
    });
}

#[test]
fn f10_the_daemon_log_holds_no_reminder_text() {
    with_task!(sb, d, t, {
        let marker = "ZQ-reminder-marker-5521";
        remind(&sb, &t, &format!("{marker} now"), PAST, "daily:09:00");
        maintain(&sb, &[]);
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
fn f11_the_resume_paste_waits_until_the_session_start_reply_has_returned() {
    with_task!(sb, d, t, {
        let _ = &d;
        sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
        poll("PAUSED", || (field(&sb, &t.id, "runtime") == "PAUSED").then_some(()));
        remind(&sb, &t, "wake up", PAST, "");
        maintain(&sb, &[]);
        wake(&sb, &t);
        // The hook call has returned. The settle time (750 ms) has not run out, so the pane is still empty.
        assert!(sb.pane_input(&t.name).is_empty());
        wait_pane(&sb, &t, &pasted(&wrapped("wake up")));
        poll("WORKING", || (field(&sb, &t.id, "turn") == "WORKING").then_some(()));
    });
}
