//! Stage 32: slash commands (slice T6), against a fake Bot API on loopback.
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
const SECRET: &str = "LEAKSECRET42";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(20);
const HELP: &str = "General: /tasks, /new <prompt>, /recover, /help. Task topic: /status, /done, /archive, /reopen, /stop, /esc, /rename <title>, /star, /unstar, /run, /recover, /restart.";
const UNKNOWN: &str = "Unknown command. Send /help in General for the list.";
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
    let cwd = sb.root().join("w").join("t6");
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

/// A later `/help` that gets its reply proves the earlier updates were handled.
fn marker(r: &Rig) {
    ask(r, GENERAL, "/help", HELP);
}

fn log(sb: &Sandbox) -> String {
    let mut text = String::new(); // no-mut: filled per file
    for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with("daemon") && n.ends_with(".err") {
            text.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    text
}

fn pane(r: &Rig) -> usize {
    r.sb.pane_input("t6").len()
}

#[test]
fn c01_status_help_and_tasks_run_and_tasks_shows_the_pending_count() {
    rig_with(|r| {
        ask(r, TOPIC, "/status", "State OPEN. Turn NEW. Runtime LIVE. Queued 0.");
        marker(r);
        hook(r.sb, &r.t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": r.t.sid, "prompt": "go"}));
        poll("WORKING", || (field(r.sb, &r.t.id, "turn") == "WORKING").then_some(()));
        ask(r, TOPIC, "more", "Claude is busy. Your message is queued.");
        say(r, None, "/tasks");
        let short = field(r.sb, &r.t.id, "short_id");
        poll("the list", || {
            sent(r.fake)
                .iter()
                .any(|(t, x)| *t == GENERAL && x.starts_with(&short) && x.contains("queued 1"))
                .then_some(())
        });
    });
}

#[test]
fn c02_done_marks_the_task_done_through_the_use_case() {
    rig_with(|r| {
        ask(r, TOPIC, "/done", "Task marked done.");
        assert!(field(r.sb, &r.t.id, "lifecycle").eq_ignore_ascii_case("DONE"));
        ask(r, TOPIC, "/done@LobstahBot", "This task is already done.");
    });
}

#[test]
fn c03_stop_keeps_the_task_open_and_esc_on_a_waiting_turn_does_nothing() {
    rig_with(|r| {
        ask(r, TOPIC, "/esc", "Claude is not working. Esc did nothing.");
        ask(r, TOPIC, "/stop", "Claude stopped. The task stays open.");
        assert!(field(r.sb, &r.t.id, "lifecycle").eq_ignore_ascii_case("OPEN"));
        ask(r, TOPIC, "/stop", "Claude was not running. The task stays open.");
    });
}

#[test]
fn c04_rename_renames_and_with_no_title_replies_with_usage() {
    rig_with(|r| {
        ask(r, TOPIC, "/rename", "Usage: /rename followed by the new title.");
        ask(r, TOPIC, "/rename New title", "Task renamed.");
        assert_eq!(field(r.sb, &r.t.id, "title"), "New title");
        assert!(sent(r.fake).iter().all(|(_, x)| !x.contains("New title")));
    });
}

#[test]
fn c06_run_with_text_is_refused_and_nothing_is_typed() {
    rig_with(|r| {
        let before = pane(r);
        ask(r, TOPIC, "/run ls", "There is no free-text shell. Use /run and tap a button.");
        ask(r, TOPIC, "/run", "No recent command to run.");
        assert_eq!(pane(r), before);
    });
}

#[test]
fn c07_delete_and_purge_get_the_unknown_reply_and_change_nothing() {
    rig_with(|r| {
        let before = pane(r);
        for text in ["/delete", "/purge", "/delete x", "/DELETE"] {
            let n = count(r.fake, TOPIC, UNKNOWN);
            say(r, Some(TOPIC), text);
            poll(text, || (count(r.fake, TOPIC, UNKNOWN) > n).then_some(()));
        }
        marker(r);
        assert!(view(r.sb, &r.t.id).is_some());
        assert!(field(r.sb, &r.t.id, "lifecycle").eq_ignore_ascii_case("OPEN"));
        assert_eq!(pane(r), before);
    });
}

#[test]
fn c08_a_command_in_the_wrong_place_gets_a_hint() {
    rig_with(|r| {
        ask(r, GENERAL, "/done", "That command works in a task topic only.");
        ask(r, TOPIC, "/tasks", "That command works in General only.");
        assert!(field(r.sb, &r.t.id, "lifecycle").eq_ignore_ascii_case("OPEN"));
    });
}

#[test]
fn c10_a_foreign_user_or_chat_and_another_bot_get_no_reply_and_change_nothing() {
    rig_with(|r| {
        let before = sent(r.fake).len();
        let helps = count(r.fake, GENERAL, HELP);
        let foreign = [
            update(Some(TOPIC), 12, 22, "/done"),
            update(Some(TOPIC), 11, 23, "/done"),
            update(Some(TOPIC), 11, 22, "/done@otherbot"),
        ];
        // One batch, in order: the owner's `/help` comes last, so its reply shows the three updates were handled.
        let mut batch = foreign.to_vec(); // no-mut: the marker is added below
        batch.push(update(None, 11, 22, "/help"));
        push(r.fake, &batch);
        poll("the help reply", || (count(r.fake, GENERAL, HELP) > helps).then_some(()));
        assert_eq!(sent(r.fake).len(), before + 1);
        assert!(field(r.sb, &r.t.id, "lifecycle").eq_ignore_ascii_case("OPEN"));
        let text = log(r.sb);
        for f in &foreign[..2] {
            let id = f["update_id"].as_i64().unwrap();
            assert!(text.contains(&format!("telegram: update {id} dropped: ")), "no drop line for {id}");
        }
        let other = foreign[2]["update_id"].as_i64().unwrap();
        assert!(text.contains(&format!("telegram: update {other} accepted")));
        assert!(!text.contains("/done"));
    });
}

#[test]
fn c11_no_argument_reaches_a_log_or_a_reply() {
    rig_with(|r| {
        ask(r, TOPIC, &format!("/rename {SECRET}"), "Task renamed.");
        ask(r, TOPIC, &format!("/delete {SECRET}"), UNKNOWN);
        ask(r, TOPIC, &format!("/run {SECRET}"), "There is no free-text shell. Use /run and tap a button.");
        marker(r);
        assert!(!log(r.sb).contains(SECRET));
        assert!(r.fake.calls().iter().filter(|c| c.method == "sendMessage").all(|c| !c.body.contains(SECRET)));
    });
}
