//! Stage 32, part two: the lifecycle commands that `telegram6.rs` leaves out, against a fake Bot API on loopback.
//! The token and every text are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(20);
const TOPIC: i64 = 501;
const GENERAL: i64 = 0;

static NEXT: AtomicI64 = AtomicI64::new(100);

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

struct Rig<'a> {
    fake: &'a FakeBot,
    sb: &'a Sandbox,
    t: Task,
}

fn rig_with(body: impl FnOnce(&Rig)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let topic = r#"{"ok":true,"result":{"message_thread_id":501}}"#;
    let script = vec![
        Reply::new("getMe", 200, ME),
        Reply::new("createForumTopic", 200, topic).times(1),
        Reply::new("getUpdates", 200, EMPTY).held(300),
    ];
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let config = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    let _d = common::started(&sb);
    let t = started(&sb);
    poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    body(&Rig { fake: &fake, sb: &sb, t });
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

/// A desktop task with a live fake claude and a waiting turn.
fn started(sb: &Sandbox) -> Task {
    let cwd = sb.root().join("w").join("t6b");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let t = Task { id, runtime_id: at["runtime_id"].as_str().unwrap().to_owned(), sid };
    poll("the fake claude", || {
        std::fs::read_to_string(sb.root().join("claude-argv.log")).is_ok_and(|l| l.contains("---")).then_some(())
    });
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    t
}

/// Every `sendMessage` as (thread, text).
fn sent(fake: &FakeBot) -> Vec<(i64, String)> {
    fake.calls()
        .iter()
        .filter(|c| c.method == "sendMessage")
        .map(|c| {
            let b: Value = serde_json::from_str(&c.body).unwrap();
            (b["message_thread_id"].as_i64().unwrap_or(GENERAL), b["text"].as_str().unwrap().to_owned())
        })
        .collect()
}

fn count(fake: &FakeBot, thread: i64, text: &str) -> usize {
    sent(fake).iter().filter(|(t, x)| *t == thread && x == text).count()
}

fn push(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn update(thread: Option<i64>, user: i64, chat: i64, text: &str) -> Value {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let mut m = json!({"message_id": id, "text": text, "from": {"id": user, "is_bot": false}, "chat": {"id": chat}}); // no-mut: the thread keys are added below
    if let Some(t) = thread {
        m["message_thread_id"] = json!(t);
        m["is_topic_message"] = json!(true);
    }
    json!({"update_id": id, "message": m})
}

/// Sends one text from the owner.
fn say(r: &Rig, thread: Option<i64>, text: &str) {
    push(r.fake, &[update(thread, 11, 22, text)]);
}

/// Sends a text and waits for its one reply in the thread. The thread is 0 for General.
fn ask(r: &Rig, thread: i64, text: &str, want: &str) {
    let before = count(r.fake, thread, want);
    say(r, (thread != GENERAL).then_some(thread), text);
    poll(want, || (count(r.fake, thread, want) > before).then_some(()));
}

const TOPIC_ONLY: &str = "That command works in a task topic only.";

fn working(r: &Rig) {
    hook(r.sb, &r.t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": r.t.sid, "prompt": "go"}));
    poll("WORKING", || (field(r.sb, &r.t.id, "turn") == "WORKING").then_some(()));
}

fn is(r: &Rig, k: &str, want: &str) -> bool {
    field(r.sb, &r.t.id, k).eq_ignore_ascii_case(want)
}

#[test]
fn d01_done_on_a_working_turn_is_refused_and_changes_nothing() {
    rig_with(|r| {
        working(r);
        ask(r, TOPIC, "/done", "Claude is working. Send /esc first. Nothing changed.");
        assert!(is(r, "lifecycle", "OPEN") && is(r, "turn", "WORKING"));
    });
}

#[test]
fn d02_archive_archives_and_a_second_archive_says_so() {
    rig_with(|r| {
        ask(r, TOPIC, "/archive", "Task archived.");
        assert!(is(r, "lifecycle", "ARCHIVED"));
        ask(r, TOPIC, "/archive", "This task is already archived.");
    });
}

#[test]
fn d03_reopen_after_done_makes_the_task_open_again() {
    rig_with(|r| {
        ask(r, TOPIC, "/done", "Task marked done.");
        ask(r, TOPIC, "/reopen", "Task reopened.");
        assert!(is(r, "lifecycle", "OPEN"));
        ask(r, TOPIC, "/reopen", "This task is already open.");
    });
}

#[test]
fn d04_a_known_command_in_a_thread_with_no_task_gets_the_no_task_line() {
    rig_with(|r| {
        ask(r, 777, "/status", TOPIC_ONLY);
        ask(r, 777, "/done", TOPIC_ONLY);
        assert!(is(r, "lifecycle", "OPEN"));
    });
}

#[test]
fn d05_esc_on_a_working_turn_interrupts_and_the_turn_waits() {
    rig_with(|r| {
        working(r);
        ask(r, TOPIC, "/esc", "Interrupted. Claude waits for your next message.");
        assert!(is(r, "lifecycle", "OPEN") && is(r, "turn", "WAITING"));
    });
}
