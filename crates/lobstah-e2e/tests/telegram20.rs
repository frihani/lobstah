//! Stage 45: the recovery summary after a daemon start, against a fake Bot API on loopback.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.
#![expect(clippy::unwrap_used, reason = "tests may unwrap")]
mod common;
use lobstah_e2e::{Daemon, FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(25);
const HEAD: &str = "Lobstah recovered after a restart. Nothing was resumed.";
const FOOT: &str = "Open a task's topic and send /recover to review it.";
const NONE_LINE: &str = "Nothing needs recovery.";
const SECRET: &str = "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6";
static NEXT: AtomicI64 = AtomicI64::new(100);

struct Task {
    id: String,
    runtime: String,
    short: String,
    sid: String,
    tmux: String,
}

struct Rig<'a> {
    fake: &'a FakeBot,
    sb: &'a Sandbox,
}

/// A daemon with one live task. With `poll` false the config turns polling off and no topic exists.
fn rig(poll: bool, body: impl FnOnce(&Rig, &Daemon, &Task)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let mut script = Vec::new(); // no-mut: the replies are pushed below
    if poll {
        script.push(Reply::new("createForumTopic", 200, r#"{"ok":true,"result":{"message_thread_id":501}}"#).times(1));
    }
    script.push(Reply::new("getMe", 200, ME));
    script.push(Reply::new("getUpdates", 200, EMPTY).held(300));
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let config = format!("telegram:\n  enabled: true\n  poll: {poll}\n  user_id: 11\n  chat_id: 22\n");
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    let d = common::started(&sb);
    let task = started(&sb, &fake, poll);
    body(&Rig { fake: &fake, sb: &sb }, &d, &task);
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

fn hook(sb: &Sandbox, id: &str, runtime: &str, payload: &Value) {
    assert_eq!(sb.hook(id, runtime, payload).unwrap(), Some(0));
}

fn started(sb: &Sandbox, fake: &FakeBot, topic: bool) -> Task {
    let cwd = sb.root().join("w").join("t20");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let runtime = at["runtime_id"].as_str().unwrap().to_owned();
    let v = poll("the session id", || Some(view(sb, &id)).filter(|v| v["claude_session_id"].is_string()));
    let sid = v["claude_session_id"].as_str().unwrap().to_owned();
    poll("the fake claude", || (launches(sb) >= 1).then_some(()));
    hook(sb, &id, &runtime, &json!({"hook_event_name": "SessionStart", "session_id": sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &id, "runtime") == "LIVE").then_some(()));
    if topic {
        poll("the topic", || (count(fake, "createForumTopic") > 0).then_some(()));
    }
    let short = v["short_id"].as_str().unwrap().to_owned();
    let tmux = v["tmux_session"].as_str().unwrap().to_owned();
    Task { id, runtime, short, sid, tmux }
}

fn argv(sb: &Sandbox) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(sb.root().join("claude-argv.log")).unwrap_or_default();
    let blocks: Vec<&str> = text.split("---\n").collect();
    let done = blocks.len().saturating_sub(1);
    blocks.iter().take(done).map(|b| b.lines().map(str::to_owned).collect()).collect()
}

fn launches(sb: &Sandbox) -> usize {
    argv(sb).len()
}

/// The task is cut off mid-turn and found INTERRUPTED after a restart. Returns the new daemon.
fn interrupt<'a>(r: &Rig<'a>, d: &Daemon, t: &Task) -> Daemon<'a> {
    let p = json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "hi"});
    hook(r.sb, &t.id, &t.runtime, &p);
    poll("WORKING", || (field(r.sb, &t.id, "turn") == "WORKING").then_some(()));
    d.stop().unwrap();
    assert_eq!(r.sb.tmux(&["kill-session", "-t", &t.tmux]).unwrap().status, Some(0));
    let again = common::started(r.sb);
    poll("INTERRUPTED_WORK", || (field(r.sb, &t.id, "recovery") == "INTERRUPTED_WORK").then_some(()));
    again
}

fn calls_of(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn count(fake: &FakeBot, method: &str) -> usize {
    calls_of(fake, method).len()
}

fn texts(fake: &FakeBot) -> Vec<String> {
    calls_of(fake, "sendMessage").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

fn summaries(fake: &FakeBot) -> Vec<String> {
    texts(fake).into_iter().filter(|t| t.starts_with(HEAD)).collect()
}

fn wait_text(fake: &FakeBot, want: &str) -> String {
    poll(want, || texts(fake).into_iter().find(|t| t.contains(want)))
}

/// A command text from user 11 in General.
fn send_general(fake: &FakeBot, text: &str) {
    send_in(fake, None, text);
}

/// A command text from user 11 in `thread`, or in General when `thread` is `None`.
fn send_in(fake: &FakeBot, thread: Option<i64>, text: &str) {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    // no-mut: the thread fields are added below
    let mut m = json!({"message_id": id, "text": text, "from": {"id": 11, "is_bot": false}, "chat": {"id": 22}});
    if let Some(t) = thread {
        m["message_thread_id"] = json!(t);
        m["is_topic_message"] = json!(true);
    }
    let body = json!({"ok": true, "result": [{"update_id": id, "message": m}]}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

#[test]
fn s1_one_interrupted_task_gets_one_summary_in_general() {
    rig(true, |r, d, t| {
        r.sb.rpc("task.rename", &json!({"selector": t.id, "title": "alpha job"})).unwrap();
        let _again = interrupt(r, d, t);
        let text = wait_text(r.fake, HEAD);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert_eq!(lines[1], "1 task(s) need recovery:");
        assert!(lines[2].starts_with(&format!("{}  alpha job", t.short)), "{text}");
        assert_eq!(lines[3], FOOT);
        let body = calls_of(r.fake, "sendMessage").into_iter().find(|b| b["text"] == text.as_str()).unwrap();
        assert!(body.get("message_thread_id").is_none_or(Value::is_null), "{body}");
        send_general(r.fake, "/recover");
        wait_text(r.fake, "1 task(s) need recovery:");
        assert_eq!(summaries(r.fake).len(), 1);
    });
}

#[test]
fn s2_a_start_with_nothing_to_recover_sends_no_summary() {
    rig(true, |r, _d, _t| {
        send_general(r.fake, "/recover");
        wait_text(r.fake, NONE_LINE);
        assert_eq!(summaries(r.fake).len(), 0);
    });
}

#[test]
fn s3_a_secret_in_the_title_is_redacted_in_the_summary() {
    rig(true, |r, d, t| {
        r.sb.rpc("task.rename", &json!({"selector": t.id, "title": format!("beta {SECRET}")})).unwrap();
        let _again = interrupt(r, d, t);
        let text = wait_text(r.fake, HEAD);
        let line = text.lines().nth(2).unwrap();
        assert!(line.starts_with(&format!("{}  beta ", t.short)), "{text}");
        assert!(line.len() > format!("{}  beta ", t.short).len(), "{text}");
        assert!(!text.contains(SECRET) && !text.contains("ghp_aB3"), "{text}");
        assert!(line.contains("[redacted]"), "{text}");
        let body = calls_of(r.fake, "sendMessage").into_iter().find(|b| b["text"] == text.as_str()).unwrap();
        let raw = body.to_string();
        assert!(raw.contains("[redacted]") && !raw.contains(SECRET) && !raw.contains("ghp_aB3"), "{raw}");
    });
}

#[test]
fn s4_a_second_start_in_the_window_sends_no_second_summary() {
    rig(true, |r, d, t| {
        let again = interrupt(r, d, t);
        wait_text(r.fake, HEAD);
        again.stop().unwrap();
        let _third = common::started(r.sb);
        assert_eq!(field(r.sb, &t.id, "recovery"), "INTERRUPTED_WORK");
        send_general(r.fake, "/recover");
        poll("the list", || texts(r.fake).into_iter().find(|x| x.lines().next() == Some("1 task(s) need recovery:")));
        assert_eq!(summaries(r.fake).len(), 1);
    });
}

#[test]
fn s5_with_polling_off_no_summary_is_queued_or_sent() {
    rig(false, |r, d, t| {
        let _again = interrupt(r, d, t);
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(count(r.fake, "sendMessage"), 0);
        assert_eq!(count(r.fake, "getUpdates"), 0);
    });
}

const TOPIC: i64 = 501;
const RESTARTING: &str = "Restarting Claude. Send an instruction when it is up.";
const RUNNING: &str = "Claude is already running for this task.";
const DONE_LINE: &str = "This task is done. Send /reopen to open it again.";
const CARD_TEXT: &str = "This task was interrupted while Claude was working.";
const TOPIC_ONLY: &str = "That command works in a task topic only.";

/// The task is stopped by the daemon: open, its Claude gone, and not interrupted work.
fn stopped(r: &Rig, t: &Task) {
    r.sb.rpc("task.stop", &json!({"selector": t.id})).unwrap();
    poll("the runtime gone", || {
        (!["LIVE", "STARTING"].contains(&field(r.sb, &t.id, "runtime").as_str())).then_some(())
    });
    assert_ne!(field(r.sb, &t.id, "recovery"), "INTERRUPTED_WORK");
    assert_eq!(field(r.sb, &t.id, "lifecycle"), "OPEN");
}

#[test]
fn t1_restart_resumes_the_stored_session_of_a_stopped_task() {
    rig(true, |r, _d, t| {
        stopped(r, t);
        assert_eq!(launches(r.sb), 1);
        send_in(r.fake, Some(TOPIC), "/restart");
        wait_text(r.fake, RESTARTING);
        let all = poll("the resumed launch", || Some(argv(r.sb)).filter(|l| l.len() >= 2));
        let l = &all[1];
        let at = l.iter().position(|w| w == "--resume").unwrap();
        assert_eq!(l[at + 1], t.sid, "{l:?}");
        assert!(!l.iter().any(|w| w == "--continue" || w == "--session-id"), "{l:?}");
        assert_eq!(all.len(), 2);
    });
}

#[test]
fn t2_restart_in_general_gets_the_topic_only_line_and_starts_nothing() {
    rig(true, |r, _d, t| {
        stopped(r, t);
        send_general(r.fake, "/restart");
        wait_text(r.fake, TOPIC_ONLY);
        send_general(r.fake, "/help");
        wait_text(r.fake, "/recover, /restart.");
        assert_eq!(launches(r.sb), 1);
        assert!(!["LIVE", "STARTING"].contains(&field(r.sb, &t.id, "runtime").as_str()));
        assert!(!texts(r.fake).iter().any(|x| x.contains("Restarting Claude")));
    });
}

#[test]
fn t3_restart_of_a_live_task_changes_nothing_waiting_or_working() {
    rig(true, |r, _d, t| {
        send_in(r.fake, Some(TOPIC), "/restart");
        wait_text(r.fake, RUNNING);
        let p = json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "hi"});
        hook(r.sb, &t.id, &t.runtime, &p);
        poll("WORKING", || (field(r.sb, &t.id, "turn") == "WORKING").then_some(()));
        send_in(r.fake, Some(TOPIC), "/restart");
        poll("the second line", || (texts(r.fake).iter().filter(|x| *x == RUNNING).count() == 2).then_some(()));
        assert_eq!(launches(r.sb), 1);
        assert_eq!(field(r.sb, &t.id, "claude_session_id"), t.sid);
        assert_eq!(field(r.sb, &t.id, "runtime"), "LIVE");
        assert_eq!(field(r.sb, &t.id, "turn"), "WORKING");
        assert!(!texts(r.fake).iter().any(|x| x.contains("Restarting Claude")));
    });
}

#[test]
fn t4_restart_of_an_interrupted_task_shows_the_recover_card_and_launches_nothing() {
    rig(true, |r, d, t| {
        let _again = interrupt(r, d, t);
        r.fake.push_front(Reply::new("sendMessage", 200, r#"{"ok":true,"result":{"message_id":701}}"#).times(1));
        send_in(r.fake, Some(TOPIC), "/restart");
        let card = poll("the card", || calls_of(r.fake, "sendMessage").into_iter().find(|b| b["text"] == CARD_TEXT));
        let rows = card["reply_markup"]["inline_keyboard"].as_array().unwrap();
        let labels: Vec<&str> =
            rows.iter().flat_map(|row| row.as_array().unwrap()).map(|b| b["text"].as_str().unwrap()).collect();
        assert_eq!(labels, ["Recover & Continue", "Leave Paused", "Mark Done"]);
        assert_eq!(launches(r.sb), 1);
        assert_eq!(field(r.sb, &t.id, "recovery"), "INTERRUPTED_WORK");
        assert!(!texts(r.fake).iter().any(|x| x.contains("Restarting Claude")));
    });
}

#[test]
fn t5_restart_of_a_done_task_says_so_and_launches_nothing() {
    rig(true, |r, _d, t| {
        r.sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        poll("DONE", || (field(r.sb, &t.id, "lifecycle") == "DONE").then_some(()));
        send_in(r.fake, Some(TOPIC), "/restart");
        wait_text(r.fake, DONE_LINE);
        assert_eq!(launches(r.sb), 1);
        assert_eq!(field(r.sb, &t.id, "lifecycle"), "DONE");
        assert!(!texts(r.fake).iter().any(|x| x.contains("Restarting Claude")));
    });
}

#[test]
fn t6_the_menu_sent_at_start_holds_restart() {
    rig(true, |r, _d, _t| {
        poll("the menu", || (count(r.fake, "setMyCommands") >= 2).then_some(()));
        for b in calls_of(r.fake, "setMyCommands") {
            let list = b["commands"].as_array().unwrap();
            let item = list.iter().find(|c| c["command"] == "restart").unwrap();
            assert_eq!(item["description"], "Bring Claude back up for this task");
            assert!(list.iter().all(|c| c["command"] != "start"));
        }
    });
}
