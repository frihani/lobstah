//! Stage 18: `lobstah sync` and `task.sync` for tier 2 and the tier 4 session check (SPEC 32.2, 32.4, 78).
//! Tier 1 (Telegram repaint) and tier 3 (stale interactions) are not built, so `repainted` and `cleared` are never sent.
//! Tier 4 rule 11 needs a DONE task with a live session. The daemon kills the session on done, so a unit test covers it.
//! The Go original has `sync` with other texts and fields, so every case returns early when `LOBSTAH_ACC_ORIGINAL=1`.
//! Each test skips when `LOBSTAH_BIN` is unset.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);
const TAGGED: &str = "#{session_name}|#{@lobstah_runtime_id}|#{@lobstah_task_id}";

macro_rules! with_sb {
    ($sb:ident, $body:block) => {{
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
        $body
    }};
}

struct Task {
    id: String,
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
        session: r["tmux_session"].as_str().unwrap().to_owned(),
        runtime_id: r["runtime_id"].as_str().unwrap().to_owned(),
        id,
        sid,
    }
}

/// A task whose runtime is LIVE.
fn live(sb: &Sandbox, name: &str) -> Task {
    let t = created(sb, name);
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    poll("the fake claude", || argv(sb).contains(&t.sid).then_some(()));
    t
}

fn working(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "go"}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

fn argv(sb: &Sandbox) -> String {
    std::fs::read_to_string(sb.root().join("claude-argv.log")).unwrap_or_default()
}

fn alive(sb: &Sandbox, t: &Task) -> bool {
    sb.tmux(&["has-session", "-t", &t.session]).unwrap().status == Some(0)
}

/// Ends the session on the sandbox socket, as a user closing it would.
fn end_session(sb: &Sandbox, t: &Task) {
    assert_eq!(sb.tmux(&["kill-session", "-t", &t.session]).unwrap().status, Some(0));
    assert!(!alive(sb, t));
}

fn sessions(sb: &Sandbox) -> String {
    sb.tmux(&["list-sessions", "-F", TAGGED]).unwrap().stdout
}

fn sync(sb: &Sandbox, args: &[&str]) -> (Option<i32>, String, String) {
    let all: Vec<&str> = ["sync"].iter().chain(args).copied().collect();
    let o = sb.cli(&all).unwrap();
    (o.status, o.stdout, o.stderr)
}

fn list_json(sb: &Sandbox) -> String {
    let o = sb.cli(&["list", "--json"]).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    o.stdout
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

const NOTHING: &str = "Nothing to sync. Everything already matches live reality.\n";

#[test]
fn y01_a_live_idle_task_whose_session_ended_is_reported_and_paused() {
    with_sb!(sb, {
        let t = live(&sb, "idle");
        let (title, short) = (field(&sb, &t.id, "title"), field(&sb, &t.id, "short_id"));
        end_session(&sb, &t);
        assert_eq!(field(&sb, &t.id, "runtime"), "LIVE");
        let (status, out, err) = sync(&sb, &[]);
        assert_eq!(status, Some(0), "{err}");
        assert_eq!(
            out,
            format!(
                "1 task(s) moved out of LIVE -- their session ended:\n  {short}  {title}\nRun `lobstah recover` on each.\n"
            )
        );
        assert_eq!(field(&sb, &t.id, "runtime"), "PAUSED");
        assert_eq!(field(&sb, &t.id, "recovery"), "RESUMABLE");
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    });
}

#[test]
fn y02_attach_resumes_the_synced_idle_task_with_the_same_session_id() {
    with_sb!(sb, {
        let t = live(&sb, "idle");
        end_session(&sb, &t);
        sync(&sb, &[]);
        let r = sb.rpc("task.attach", &json!({"selector": t.id})).unwrap();
        assert_eq!(r["resumed"], true);
        poll("the resumed claude", || (argv(&sb).matches(&t.sid).count() >= 2).then_some(()));
        assert_eq!(field(&sb, &t.id, "claude_session_id"), t.sid);
        assert!(alive(&sb, &t));
    });
}

#[test]
fn y03_a_working_task_is_interrupted_with_an_error_turn_and_recover_resumes_it() {
    with_sb!(sb, {
        let t = live(&sb, "busy");
        working(&sb, &t);
        end_session(&sb, &t);
        let (status, out, _) = sync(&sb, &[]);
        assert_eq!(status, Some(0));
        assert!(out.starts_with("1 task(s) moved out of LIVE"), "{out}");
        assert_eq!(field(&sb, &t.id, "runtime"), "INTERRUPTED");
        assert_eq!(field(&sb, &t.id, "recovery"), "INTERRUPTED_WORK");
        assert_eq!(field(&sb, &t.id, "turn"), "ERROR");
        let r = sb.rpc("task.recover", &json!({"selector": t.id, "action": "recover"})).unwrap();
        assert_eq!(r["started"], true);
        poll("the resumed claude", || (argv(&sb).matches(&t.sid).count() >= 2).then_some(()));
        assert_eq!(field(&sb, &t.id, "claude_session_id"), t.sid);
    });
}

#[test]
fn y04_a_dry_run_reports_the_same_and_changes_nothing() {
    with_sb!(sb, {
        let t = live(&sb, "busy");
        working(&sb, &t);
        end_session(&sb, &t);
        let before = list_json(&sb);
        let (status, out, _) = sync(&sb, &["--dry-run"]);
        assert_eq!(status, Some(0));
        assert!(out.starts_with("1 task(s) would move out of LIVE"), "{out}");
        assert_eq!(list_json(&sb), before);
        assert_eq!(field(&sb, &t.id, "runtime"), "LIVE");
        let (_, real, _) = sync(&sb, &[]);
        assert!(real.starts_with("1 task(s) moved out of LIVE"), "{real}");
    });
}

#[test]
fn y05_a_healthy_live_task_is_untouched() {
    with_sb!(sb, {
        let t = live(&sb, "ok");
        working(&sb, &t);
        let before = list_json(&sb);
        let (status, out, _) = sync(&sb, &[]);
        assert_eq!((status, out.as_str()), (Some(0), NOTHING));
        assert_eq!(list_json(&sb), before);
        assert!(alive(&sb, &t));
        assert_eq!(field(&sb, &t.id, "turn"), "WORKING");
    });
}

#[test]
fn y06_a_second_sync_reports_nothing() {
    with_sb!(sb, {
        let t = live(&sb, "idle");
        end_session(&sb, &t);
        assert!(sync(&sb, &[]).1.starts_with("1 task(s)"));
        let (status, out, _) = sync(&sb, &[]);
        assert_eq!((status, out.as_str()), (Some(0), NOTHING));
    });
}

#[test]
fn y07_a_done_task_with_no_session_is_not_a_contradiction() {
    with_sb!(sb, {
        let t = live(&sb, "fin");
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        poll("the session to end", || (!alive(&sb, &t)).then_some(()));
        let (status, out, _) = sync(&sb, &[]);
        assert_eq!((status, out.as_str()), (Some(0), NOTHING));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
    });
}

#[test]
fn y08_no_tmux_server_and_no_live_tasks_gives_an_empty_result() {
    with_sb!(sb, {
        assert!(sb.tmux(&["list-sessions"]).unwrap().status != Some(0));
        let (status, out, _) = sync(&sb, &[]);
        assert_eq!((status, out.as_str()), (Some(0), NOTHING));
        let r = sb.rpc("task.sync", &json!({})).unwrap();
        assert_eq!(r, json!({}));
    });
}

#[test]
fn y09_json_omits_empty_fields_and_lists_task_views() {
    with_sb!(sb, {
        let (status, out, _) = sync(&sb, &["--json"]);
        assert_eq!(status, Some(0));
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), json!({}));
        let t = live(&sb, "idle");
        end_session(&sb, &t);
        let dry: Value = serde_json::from_str(&sync(&sb, &["--json", "--dry-run"]).1).unwrap();
        let mut keys: Vec<&String> = dry.as_object().unwrap().keys().collect(); // no-mut: sort needs &mut
        keys.sort();
        assert_eq!(keys, ["dry_run", "interrupted"]);
        assert_eq!(dry["dry_run"], true);
        assert_eq!(dry["interrupted"][0]["id"], t.id);
        assert_eq!(dry["interrupted"][0]["runtime"], "LIVE");
        let real: Value = serde_json::from_str(&sync(&sb, &["--json"]).1).unwrap();
        assert_eq!(real.as_object().unwrap().keys().collect::<Vec<_>>(), ["interrupted"]);
        assert_eq!(real["interrupted"][0]["runtime"], "PAUSED");
        assert_eq!(real["interrupted"][0]["short_id"], field(&sb, &t.id, "short_id"));
    });
}

#[test]
fn y10_sync_never_creates_or_ends_a_session() {
    with_sb!(sb, {
        let (a, b) = (live(&sb, "a"), live(&sb, "b"));
        end_session(&sb, &a);
        let before = sessions(&sb);
        sync(&sb, &["--dry-run"]);
        assert_eq!(sessions(&sb), before);
        sync(&sb, &[]);
        assert_eq!(sessions(&sb), before);
        assert!(alive(&sb, &b) && !alive(&sb, &a));
    });
}

#[test]
fn y11_the_session_of_another_task_is_untouched() {
    with_sb!(sb, {
        let (a, b) = (live(&sb, "a"), live(&sb, "b"));
        working(&sb, &b);
        end_session(&sb, &a);
        let other = view(&sb, &b.id).unwrap();
        sync(&sb, &[]);
        assert_eq!(view(&sb, &b.id).unwrap(), other);
        assert_eq!(field(&sb, &a.id, "runtime"), "PAUSED");
    });
}

#[test]
fn y12_the_daemon_log_has_no_title() {
    with_sb!(sb, {
        let t = live(&sb, "idle");
        let marker = "SyncMarkerTitleQ7";
        sb.rpc("task.rename", &json!({"selector": t.id, "title": marker})).unwrap();
        end_session(&sb, &t);
        let (_, out, _) = sync(&sb, &[]);
        assert!(out.contains(marker), "{out}");
        assert!(!daemon_logs(&sb).contains(marker));
    });
}

#[test]
fn y13_run_and_esc_refuse_a_task_that_sync_marked() {
    with_sb!(sb, {
        let t = live(&sb, "busy");
        working(&sb, &t);
        end_session(&sb, &t);
        sync(&sb, &[]);
        let r = sb.rpc("task.run", &json!({"selector": t.id, "command": "make test", "source": "typed"}));
        assert!(r.is_err(), "{r:?}");
        // The turn is ERROR, so esc has nothing to interrupt. It still starts no session.
        let o = sb.cli_stopesc(&["esc", &t.id], None).unwrap();
        assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
        assert!(o.stdout.contains("has no working turn to interrupt."), "{}", o.stdout);
        assert!(!alive(&sb, &t));
        assert_eq!(field(&sb, &t.id, "runtime"), "INTERRUPTED");
    });
}

#[test]
fn y14_a_new_session_carries_the_task_and_runtime_tags() {
    with_sb!(sb, {
        let t = live(&sb, "tag");
        let line = format!("{}|{}|{}\n", t.session, t.runtime_id, t.id);
        poll("the tags", || sessions(&sb).contains(&line).then_some(()));
    });
}

#[test]
fn y15_a_resumed_session_gets_the_new_runtime_id_and_syncs_clean() {
    with_sb!(sb, {
        let t = live(&sb, "idle");
        end_session(&sb, &t);
        sync(&sb, &[]);
        let r = sb.rpc("task.attach", &json!({"selector": t.id})).unwrap();
        let new_id = r["runtime_id"].as_str().unwrap().to_owned();
        assert_ne!(new_id, t.runtime_id);
        let line = format!("{}|{}|{}\n", t.session, new_id, t.id);
        poll("the new tags", || sessions(&sb).contains(&line).then_some(()));
        let (status, out, _) = sync(&sb, &[]);
        assert_eq!((status, out.as_str()), (Some(0), NOTHING));
        assert!(alive(&sb, &t));
    });
}

#[test]
fn y16_a_starting_task_whose_session_ended_is_paused() {
    with_sb!(sb, {
        let t = created(&sb, "fresh");
        assert_eq!(field(&sb, &t.id, "runtime"), "STARTING");
        end_session(&sb, &t);
        let (status, out, _) = sync(&sb, &[]);
        assert_eq!(status, Some(0));
        assert!(out.starts_with("1 task(s) moved"), "{out}");
        assert_eq!(field(&sb, &t.id, "runtime"), "PAUSED");
        assert_eq!(field(&sb, &t.id, "turn"), "NEW");
    });
}
