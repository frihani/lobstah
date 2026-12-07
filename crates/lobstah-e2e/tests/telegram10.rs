//! Stage 35: a text in a thread no task owns makes a task that takes over the thread, and slash text Lobstah
//! does not own goes to Claude from a task topic. A fake Bot API on loopback. The token and every text are made-up.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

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
const NEW_THREAD: i64 = 777;
const ACK: &str = "\u{1f99e} Ok";
const UNKNOWN: &str = "Unknown command. Send /help in General for the list.";
const NO_SHELL: &str = "There is no free-text shell. Use /run and tap a button.";
const NO_OPEN: &str = "No open tasks.";
const WS: &str = "ws";

static NEXT: AtomicI64 = AtomicI64::new(100);

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
    name: String,
}

struct Rig<'a> {
    fake: &'a FakeBot,
    sb: &'a Sandbox,
}

fn rig_with(topic_scripted: bool, body: impl FnOnce(&Rig)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let topic = r#"{"ok":true,"result":{"message_thread_id":501}}"#;
    let mut script = vec![Reply::new("getMe", 200, ME), Reply::new("getUpdates", 200, EMPTY).held(300)]; // no-mut: the topic reply is added below
    if topic_scripted {
        script.push(Reply::new("createForumTopic", 200, topic).times(1));
    }
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let ws = sb.root().join(WS);
    std::fs::create_dir_all(&ws).unwrap();
    let config = format!(
        "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\nworkspace:\n  tasks: {}\n",
        ws.display()
    );
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    let _d = common::started(&sb);
    poll("the first poll", || fake.calls().iter().any(|c| c.method == "getUpdates").then_some(()));
    body(&Rig { fake: &fake, sb: &sb });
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

fn tasks(sb: &Sandbox) -> Vec<Value> {
    sb.rpc("task.list", &json!({"all": true})).unwrap()["tasks"].as_array().unwrap().clone()
}

fn view(sb: &Sandbox, id: &str) -> Option<Value> {
    tasks(sb).into_iter().find(|t| t["id"] == id)
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    view(sb, id).and_then(|v| v[k].as_str().map(str::to_owned)).unwrap_or_default()
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

fn describe(sb: &Sandbox, id: &str, name: &str) -> Task {
    let sid = poll("the session id", || view(sb, id)?["claude_session_id"].as_str().map(str::to_owned));
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    Task { id: id.to_owned(), runtime_id: at["runtime_id"].as_str().unwrap().to_owned(), sid, name: name.to_owned() }
}

fn session_start(sb: &Sandbox, t: &Task) {
    poll("the fake claude", || {
        std::fs::read_to_string(sb.root().join("claude-argv.log")).is_ok_and(|l| l.contains("---")).then_some(())
    });
    hook(sb, t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
}

/// A desktop task in `name` with topic 501 and a live fake claude.
fn desktop(r: &Rig, name: &str) -> Task {
    let cwd = r.sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let made = r.sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let t = describe(r.sb, made["task_id"].as_str().unwrap(), name);
    poll("the topic", || (calls(r.fake, "createForumTopic").len() == 1).then_some(()));
    session_start(r.sb, &t);
    t
}

fn calls(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

/// Every `sendMessage` as (thread, text).
fn sent(fake: &FakeBot) -> Vec<(i64, String)> {
    calls(fake, "sendMessage")
        .iter()
        .map(|b| (b["message_thread_id"].as_i64().unwrap_or(0), b["text"].as_str().unwrap().to_owned()))
        .collect()
}

fn count(fake: &FakeBot, thread: i64, text: &str) -> usize {
    sent(fake).iter().filter(|(t, x)| *t == thread && x == text).count()
}

fn wait_text(fake: &FakeBot, thread: i64, text: &str) {
    poll(text, || (count(fake, thread, text) >= 1).then_some(()));
}

fn update(user: i64, chat: i64, thread: i64, text: &str) -> Value {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": id, "text": text, "from": {"id": user, "is_bot": false}, "chat": {"id": chat},
        "message_thread_id": thread, "is_topic_message": true});
    json!({"update_id": id, "message": m})
}

fn push(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn say(r: &Rig, thread: i64, text: &str) {
    push(r.fake, &[update(11, 22, thread, text)]);
}

fn pane(r: &Rig, name: &str) -> String {
    String::from_utf8_lossy(&r.sb.pane_input(name)).into_owned()
}

fn pasted(text: &str) -> String {
    format!("\u{1b}[200~{text}\u{1b}[201~\n")
}

fn settle() {
    std::thread::sleep(Duration::from_millis(500));
}

fn wait_pane(r: &Rig, name: &str, want: &str) {
    poll("the paste", || (pane(r, name).len() >= want.len()).then_some(()));
    settle();
    assert_eq!(pane(r, name), want);
}

/// The one task a Telegram text made: waits for it and plays its `SessionStart`.
fn made_by_telegram(r: &Rig) -> Task {
    let id =
        poll("the task", || tasks(r.sb).iter().find(|t| t["origin"] == "telegram")?["id"].as_str().map(str::to_owned));
    let t = describe(r.sb, &id, WS);
    assert!(r.sb.pane_input(WS).is_empty(), "nothing is pasted before the session starts");
    session_start(r.sb, &t);
    t
}

/// A turn that ends, so the next text is pasted at once.
fn finish_turn(r: &Rig, t: &Task) {
    hook(r.sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "go"}));
    hook(r.sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "done"}));
    poll("waiting", || (field(r.sb, &t.id, "turn") != "WORKING").then_some(()));
}

#[test]
fn u1_a_text_in_an_unknown_topic_makes_a_task_that_takes_over_the_thread() {
    rig_with(false, |r| {
        say(r, NEW_THREAD, "first words");
        let t = made_by_telegram(r);
        assert_eq!(field(r.sb, &t.id, "origin"), "telegram");
        wait_pane(r, &t.name, &pasted("first words"));
        wait_text(r.fake, NEW_THREAD, ACK);
        settle();
        assert_eq!(count(r.fake, NEW_THREAD, ACK), 1);
        assert!(calls(r.fake, "createForumTopic").is_empty(), "the thread is the topic");
        assert_eq!(tasks(r.sb).len(), 1);
    });
}

#[test]
fn u2_a_second_text_in_the_same_thread_goes_to_the_same_task() {
    rig_with(false, |r| {
        say(r, NEW_THREAD, "first words");
        let t = made_by_telegram(r);
        wait_pane(r, &t.name, &pasted("first words"));
        finish_turn(r, &t);
        say(r, NEW_THREAD, "second words");
        wait_pane(r, &t.name, &format!("{}{}", pasted("first words"), pasted("second words")));
        assert_eq!(tasks(r.sb).len(), 1);
        assert!(calls(r.fake, "createForumTopic").is_empty());
    });
}

#[test]
fn u3_tasks_in_an_unknown_thread_answers_there_and_makes_no_task() {
    rig_with(false, |r| {
        say(r, 888, "/tasks");
        wait_text(r.fake, 888, NO_OPEN);
        settle();
        assert!(tasks(r.sb).is_empty());
        assert!(calls(r.fake, "createForumTopic").is_empty());
    });
}

#[test]
fn u4_new_in_an_unknown_thread_makes_a_task_that_takes_over_the_thread() {
    rig_with(false, |r| {
        say(r, 888, "/new hello");
        let t = made_by_telegram(r);
        wait_pane(r, &t.name, &pasted("hello"));
        wait_text(r.fake, 888, ACK);
        assert!(calls(r.fake, "createForumTopic").is_empty());
        assert_eq!(tasks(r.sb).len(), 1);
    });
}

#[test]
fn u5_the_taken_over_topic_is_renamed_once_to_the_task_title() {
    rig_with(false, |r| {
        say(r, NEW_THREAD, "first words");
        let _t = made_by_telegram(r);
        let edits = poll("the rename", || {
            let e = calls(r.fake, "editForumTopic");
            (!e.is_empty()).then_some(e)
        });
        settle();
        let edits = calls(r.fake, "editForumTopic").len().max(edits.len());
        assert_eq!(edits, 1);
        let body = &calls(r.fake, "editForumTopic")[0];
        assert_eq!(body["message_thread_id"], NEW_THREAD);
        assert!(body["name"].as_str().unwrap().contains(WS), "{body}");
    });
}

#[test]
fn u6_slash_text_lobstah_does_not_own_reaches_claude_once_as_typed() {
    rig_with(true, |r| {
        let t = desktop(r, "t10a");
        say(r, TOPIC, "/clear");
        wait_pane(r, &t.name, &pasted("/clear"));
        wait_text(r.fake, TOPIC, ACK);
    });
}

#[test]
fn u7_delete_purge_and_free_text_run_never_reach_claude() {
    rig_with(true, |r| {
        let t = desktop(r, "t10b");
        for (text, line) in [("/delete", UNKNOWN), ("/purge", UNKNOWN), ("/run ls", NO_SHELL)] {
            let n = count(r.fake, TOPIC, line);
            say(r, TOPIC, text);
            poll(text, || (count(r.fake, TOPIC, line) > n).then_some(()));
        }
        settle();
        assert!(r.sb.pane_input(&t.name).is_empty());
        say(r, TOPIC, "/clear");
        wait_pane(r, &t.name, &pasted("/clear"));
        assert_eq!(tasks(r.sb).len(), 1);
    });
}

#[test]
fn u8_a_foreign_user_or_chat_in_an_unknown_thread_makes_nothing_and_gets_no_answer() {
    rig_with(false, |r| {
        push(r.fake, &[update(12, 22, 999, "hello"), update(11, 23, 999, "hello"), update(11, 22, 999, "/tasks")]);
        wait_text(r.fake, 999, NO_OPEN);
        settle();
        assert_eq!(sent(r.fake).len(), 1, "only the owner's command is answered");
        assert!(tasks(r.sb).is_empty());
    });
}
