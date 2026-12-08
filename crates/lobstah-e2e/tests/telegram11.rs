//! Stage 36: question cards with one button per option, against a fake Bot API on loopback.
//! The token, the question text and the secret are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(20);
const TOPIC: i64 = 501;
const ANSWERED: &str = "Already answered.";
const NAME: &str = "t11";
const QUESTION: &str = "Which database should we use for the zebra service?";
const LABELS: [&str; 3] = ["Postgres zebra", "Option B (\u{e9})", "SQLite zebra"];

static NEXT: AtomicI64 = AtomicI64::new(100);
static HOOKS: AtomicI64 = AtomicI64::new(0);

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

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    CardsOff,
}

fn rig_with(mode: Mode, body: impl FnOnce(&Rig)) {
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
    let cards = if mode == Mode::CardsOff { "false" } else { "true" };
    let config = format!(
        "telegram:\n  enabled: true\n  poll: true\n  permission_cards: {cards}\n  user_id: 11\n  chat_id: 22\n"
    );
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

fn started(sb: &Sandbox) -> Task {
    let cwd = sb.root().join("w").join(NAME);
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

fn bodies(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn answers(fake: &FakeBot) -> Vec<String> {
    bodies(fake, "answerCallbackQuery").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

fn push(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn tap_update(user: i64, chat: i64, thread: i64, message: i64, data: &str) -> Value {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": message, "message_thread_id": thread, "is_topic_message": true, "chat": {"id": chat}});
    let q = json!({"id": format!("cq{id}"), "from": {"id": user, "is_bot": false}, "data": data, "message": m});
    json!({"update_id": id, "callback_query": q})
}

fn tap(r: &Rig, message: i64, data: &str) {
    push(r.fake, &[tap_update(11, 22, TOPIC, message, data)]);
}

fn settle() {
    std::thread::sleep(Duration::from_millis(400));
}

fn wait_answers(r: &Rig, n: usize) -> Vec<String> {
    poll("the answers", || (answers(r.fake).len() >= n).then(|| answers(r.fake)))
}

type Hook<'s> = ScopedJoinHandle<'s, (Option<i32>, String)>;

/// Question cards sent so far.
fn cards(fake: &FakeBot) -> Vec<Value> {
    bodies(fake, "sendMessage")
        .into_iter()
        .filter(|b| b["text"].as_str().unwrap().starts_with("Claude asks:"))
        .collect()
}

fn options(secret: &str) -> Value {
    json!([
        {"label": LABELS[0], "description": format!("fast, key {secret}")},
        {"label": LABELS[1], "description": "middle"},
        {"label": LABELS[2], "description": "small"},
    ])
}

fn one_question(options: &Value, multi: bool) -> Value {
    json!({"question": QUESTION, "header": "DB", "multiSelect": multi, "options": options})
}

fn event(r: &Rig, questions: &Value) -> Value {
    let input = json!({"questions": questions});
    json!({"hook_event_name": "PreToolUse", "session_id": r.t.sid, "tool_name": "AskUserQuestion", "tool_input": input})
}

/// Runs the real `lobstah hook` for a question in a thread. Returns it, the card and its buttons as data.
fn ask<'s, 'e: 's>(
    r: &'s Rig<'e>,
    s: &'s Scope<'s, 'e>,
    message: i64,
    questions: &Value,
) -> (Hook<'s>, Value, Vec<String>) {
    let before = cards(r.fake).len();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    let payload = event(r, questions);
    let name = format!("q{}", HOOKS.fetch_add(1, Ordering::SeqCst));
    let handle = s.spawn(move || r.sb.hook_stdout(&name, &r.t.id, &r.t.runtime_id, &payload).unwrap());
    let card = poll("the card", || cards(r.fake).get(before).cloned());
    settle();
    let data = card["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().iter().map(|b| b["callback_data"].as_str().unwrap().to_owned()))
        .collect();
    (handle, card, data)
}

fn finish(h: Hook) -> (Option<i32>, String) {
    let start = Instant::now();
    while !h.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(40), "the hook did not return");
        std::thread::sleep(Duration::from_millis(50));
    }
    h.join().unwrap()
}

fn buttons(card: &Value) -> Vec<String> {
    let rows = card["reply_markup"]["inline_keyboard"].as_array().unwrap();
    rows.iter().flat_map(|row| row.as_array().unwrap().iter().map(|b| b["text"].as_str().unwrap().to_owned())).collect()
}

fn cleared(fake: &FakeBot) -> usize {
    fake.calls().iter().filter(|c| c.method == "editMessageReplyMarkup").count()
}

fn card_id(data: &[String]) -> i64 {
    data[0].split(':').nth(1).unwrap().parse().unwrap()
}

fn expected(questions: &Value, label: &str) -> Value {
    let input = json!({"questions": questions, "answers": {QUESTION: label}});
    json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "allow", "updatedInput": input}})
}

fn fake_secret() -> String {
    ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat()
}

#[test]
fn q01_the_card_has_one_button_per_option_in_order_with_redacted_text() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let secret = fake_secret();
            let (hook, card, data) = ask(r, s, 7001, &json!([one_question(&options(&secret), false)]));
            assert_eq!(buttons(&card), LABELS);
            assert_eq!(card["disable_notification"], false);
            let text = card["text"].as_str().unwrap();
            assert!(text.starts_with("Claude asks:\nWhich database"), "{text}");
            assert!(text.contains("[redacted]") && !text.contains("abcdefghij"), "{text}");
            assert!(text.contains("2. Option B (\u{e9}): middle"), "{text}");
            let want: Vec<String> = (0..3).map(|i| format!("q:{}:{i}", card_id(&data))).collect();
            assert_eq!(data, want);
            assert!(!hook.is_finished());
            tap(r, 7001, &data[0]);
            finish(hook);
            assert_eq!(r.fake.calls().iter().filter(|c| c.body.contains("abcdefghij")).count(), 0);
        });
    });
}

#[test]
fn q02_a_tap_on_option_two_makes_the_hook_print_that_label() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let questions = json!([one_question(&options("none"), false)]);
            let (hook, _card, data) = ask(r, s, 7002, &questions);
            tap(r, 7002, &data[1]);
            let (code, out) = finish(hook);
            assert_eq!(code, Some(0));
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), expected(&questions, LABELS[1]));
            assert_eq!(wait_answers(r, 1), ["Answered."]);
            poll("the buttons cleared", || (cleared(r.fake) >= 1).then_some(()));
            poll("the line", || {
                bodies(r.fake, "sendMessage").iter().any(|b| b["text"] == "Answered: option 2.").then_some(())
            });
            assert_eq!(field(r.sb, &r.t.id, "turn"), "WORKING");
        });
    });
}

#[test]
fn q03_a_second_tap_is_already_answered_and_the_output_is_unchanged() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let questions = json!([one_question(&options("none"), false)]);
            let (hook, _card, data) = ask(r, s, 7003, &questions);
            tap(r, 7003, &data[1]);
            let (_, out) = finish(hook);
            wait_answers(r, 1);
            tap(r, 7003, &data[2]);
            assert_eq!(wait_answers(r, 2)[1], ANSWERED);
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), expected(&questions, LABELS[1]));
            assert_eq!(cleared(r.fake), 1);
        });
    });
}

#[test]
fn q04_forged_taps_resolve_nothing_and_then_a_real_tap_does() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let questions = json!([one_question(&options("none"), false)]);
            let (hook, _card, data) = ask(r, s, 7004, &questions);
            let id = card_id(&data);
            let forged = [
                tap_update(11, 22, TOPIC, 7004, &format!("q:{}:1", id + 1000)),
                tap_update(11, 22, TOPIC, 7004, &format!("q:{id}:7")),
                tap_update(11, 22, TOPIC + 1, 7004, &data[0]),
                tap_update(11, 22, TOPIC, 7999, &data[0]),
                tap_update(11, 22, TOPIC, 7004, &format!("p:{id}:1")),
            ];
            push(r.fake, &forged);
            wait_answers(r, 5);
            settle();
            assert_eq!(answers(r.fake).len(), 5);
            assert!(answers(r.fake).iter().all(|a| a == ANSWERED), "{:?}", answers(r.fake));
            assert!(!hook.is_finished(), "a forged tap resolved the hook");
            tap(r, 7004, &data[2]);
            let (_, out) = finish(hook);
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), expected(&questions, LABELS[2]));
        });
    });
}

#[test]
fn q05_a_foreign_user_or_chat_gets_no_answer_and_resolves_nothing() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let questions = json!([one_question(&options("none"), false)]);
            let (hook, _card, data) = ask(r, s, 7005, &questions);
            let foreign = [tap_update(99, 22, TOPIC, 7005, &data[0]), tap_update(11, 23, TOPIC, 7005, &data[0])];
            push(r.fake, &foreign);
            settle();
            settle();
            assert!(answers(r.fake).is_empty(), "{:?}", answers(r.fake));
            assert!(!hook.is_finished());
            tap(r, 7005, &data[0]);
            let (_, out) = finish(hook);
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), expected(&questions, LABELS[0]));
        });
    });
}

#[test]
fn q06_unsupported_shapes_give_no_decision_and_send_no_card() {
    rig_with(Mode::Normal, |r| {
        let five: Vec<Value> = (0..5).map(|_| one_question(&options("none"), false)).collect();
        let many = json!(five);
        let multi = json!([one_question(&options("none"), true)]);
        for (i, questions) in [many, multi].iter().enumerate() {
            let payload = event(r, questions);
            let (code, out) = r.sb.hook_stdout(&format!("shape{i}"), &r.t.id, &r.t.runtime_id, &payload).unwrap();
            assert_eq!((code, out.as_str()), (Some(0), ""));
        }
        settle();
        assert!(cards(r.fake).is_empty());
        assert!(bodies(r.fake, "sendMessage").iter().all(|b| !b["text"].as_str().unwrap().contains("zebra")));
    });
}

#[test]
fn q07_with_the_switch_off_there_is_no_decision_and_no_card() {
    rig_with(Mode::CardsOff, |r| {
        let payload = event(r, &json!([one_question(&options("none"), false)]));
        let (code, out) = r.sb.hook_stdout("off", &r.t.id, &r.t.runtime_id, &payload).unwrap();
        assert_eq!((code, out.as_str()), (Some(0), ""));
        settle();
        assert!(cards(r.fake).is_empty());
        assert_ne!(field(r.sb, &r.t.id, "turn"), "QUESTION");
    });
}
