//! Stage 33: permission cards with `Allow once` and `Deny`, against a fake Bot API on loopback.
//! The token, the command and the secret are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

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
const NAME: &str = "t8";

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
    PollOff,
    CardsOff,
    ShortExpiry,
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
    let mut sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100); // no-mut: the env may grow
    if mode == Mode::ShortExpiry {
        sb = sb.with_env("LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS", "2000");
    }
    let poll_on = if mode == Mode::PollOff { "false" } else { "true" };
    let cards = if mode == Mode::CardsOff { "false" } else { "true" };
    let config = format!(
        "telegram:\n  enabled: true\n  poll: {poll_on}\n  permission_cards: {cards}\n  user_id: 11\n  chat_id: 22\n"
    );
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    let _d = common::started(&sb);
    let t = started(&sb);
    if mode != Mode::PollOff {
        poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    }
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

/// The texts of every callback answer, in order.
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

/// Cards sent so far.
fn cards(fake: &FakeBot) -> Vec<Value> {
    bodies(fake, "sendMessage").into_iter().filter(|b| b["text"].as_str().unwrap().starts_with("Claude asks")).collect()
}

fn permission(r: &Rig, command: &str) -> Value {
    let input = json!({"command": command, "description": "do not show this"});
    json!({"hook_event_name": "PermissionRequest", "session_id": r.t.sid, "tool_name": "Bash", "tool_input": input})
}

/// Runs the real `lobstah hook` for a permission request in a thread. Returns it, the card and its buttons as data.
fn ask<'s, 'e: 's>(
    r: &'s Rig<'e>,
    s: &'s Scope<'s, 'e>,
    message: i64,
    command: &str,
) -> (Hook<'s>, Value, Vec<String>) {
    let before = cards(r.fake).len();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    let payload = permission(r, command);
    let name = format!("p{}", HOOKS.fetch_add(1, Ordering::SeqCst));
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

fn allow_json() -> Value {
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "allow"}}})
}

fn buttons(card: &Value) -> Vec<String> {
    let rows = card["reply_markup"]["inline_keyboard"].as_array().unwrap();
    rows.iter().flat_map(|row| row.as_array().unwrap().iter().map(|b| b["text"].as_str().unwrap().to_owned())).collect()
}

fn cleared(fake: &FakeBot) -> usize {
    fake.calls().iter().filter(|c| c.method == "editMessageReplyMarkup").count()
}

#[test]
fn a01_the_card_has_two_buttons_and_allow_once_reaches_the_hook() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let secret = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
            let (hook, card, data) = ask(r, s, 6001, &format!("curl -H 'x-api-key: {secret}' https://example.test"));
            assert_eq!(buttons(&card), ["Allow once", "Deny"]);
            assert_eq!(card["disable_notification"], false);
            let text = card["text"].as_str().unwrap();
            assert!(
                text.contains("[redacted]") && !text.contains("abcdefghij") && !text.contains("do not show"),
                "{text}"
            );
            assert!(data.iter().all(|d| d.starts_with("p:") && d.len() <= 64), "{data:?}");
            assert!(!hook.is_finished());
            tap(r, 6001, &data[0]);
            let (code, out) = finish(hook);
            assert_eq!(code, Some(0));
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), allow_json());
            assert!(!out.contains("updatedPermissions") && !out.contains("setMode"));
            wait_answers(r, 1);
            poll("the buttons cleared", || (cleared(r.fake) >= 1).then_some(()));
            assert_eq!(answers(r.fake), ["Allowed once."]);
            // A second tap answers "Already answered." and nothing else changes.
            tap(r, 6001, &data[1]);
            assert_eq!(wait_answers(r, 2)[1], ANSWERED);
            let secrets = r.fake.calls().iter().filter(|c| c.body.contains("abcdefghij")).count();
            assert_eq!(secrets, 0);
        });
    });
}

#[test]
fn a02_deny_reaches_the_hook_with_a_fixed_message() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = ask(r, s, 6002, "rm -rf build");
            tap(r, 6002, &data[1]);
            let (code, out) = finish(hook);
            assert_eq!(code, Some(0));
            let v: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["hookSpecificOutput"]["decision"]["behavior"], "deny");
            assert_eq!(v["hookSpecificOutput"]["decision"]["message"], "Denied from Telegram.");
            assert_eq!(wait_answers(r, 1), ["Denied."]);
        });
    });
}

#[test]
fn a03_forged_and_foreign_taps_allow_nothing() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = ask(r, s, 6003, "ls");
            let id: i64 = data[0].split(':').nth(1).unwrap().parse().unwrap();
            let forged = [
                tap_update(11, 22, TOPIC, 6003, &format!("p:{}:1", id + 1000)),
                tap_update(11, 22, TOPIC + 1, 6003, &data[0]),
                tap_update(11, 22, TOPIC, 6999, &data[0]),
            ];
            let foreign = [tap_update(99, 22, TOPIC, 6003, &data[0]), tap_update(11, 23, TOPIC, 6003, &data[0])];
            let batch: Vec<Value> = foreign.iter().chain(forged.iter()).cloned().collect();
            push(r.fake, &batch);
            let got = wait_answers(r, 3);
            settle();
            assert_eq!(answers(r.fake).len(), 3, "{got:?}");
            assert!(answers(r.fake).iter().all(|a| a == ANSWERED), "{got:?}");
            assert!(!hook.is_finished(), "a forged tap resolved the hook");
            tap(r, 6003, &data[0]);
            let (_, out) = finish(hook);
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), allow_json());
        });
    });
}

#[test]
fn a04_with_poll_off_the_hook_returns_at_once_and_sends_nothing() {
    rig_with(Mode::PollOff, |r| {
        let payload = permission(r, "ls");
        let (code, out) = r.sb.hook_stdout("off", &r.t.id, &r.t.runtime_id, &payload).unwrap();
        assert_eq!((code, out.as_str()), (Some(0), ""));
        assert!(r.fake.calls().iter().all(|c| c.method != "sendMessage"));
    });
}

#[test]
fn a07_with_the_cards_switch_off_the_hook_returns_at_once_and_sends_no_card() {
    rig_with(Mode::CardsOff, |r| {
        let payload = permission(r, "ls");
        let (code, out) = r.sb.hook_stdout("cards-off", &r.t.id, &r.t.runtime_id, &payload).unwrap();
        assert_eq!((code, out.as_str()), (Some(0), ""));
        settle();
        assert!(cards(r.fake).is_empty());
        assert_ne!(field(r.sb, &r.t.id, "turn"), "PERMISSION", "no interaction means no PERMISSION turn");
    });
}

#[test]
fn a05_an_expired_card_gives_no_decision_and_a_late_tap_is_already_answered() {
    rig_with(Mode::ShortExpiry, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = ask(r, s, 6005, "ls");
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            tap(r, 6005, &data[0]);
            assert_eq!(wait_answers(r, 1), [ANSWERED]);
        });
    });
}

#[test]
fn a06_a_stop_while_pending_cancels_and_the_hook_decides_nothing() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = ask(r, s, 6006, "ls");
            hook_event(r, &json!({"hook_event_name": "Stop", "session_id": r.t.sid}));
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            tap(r, 6006, &data[0]);
            assert_eq!(wait_answers(r, 1), [ANSWERED]);
        });
    });
}

fn hook_event(r: &Rig, payload: &Value) {
    hook(r.sb, &r.t, payload);
}
