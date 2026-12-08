//! Stage 46, part two: question cards for several questions, asked one after the other.
//! The token and the texts are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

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
const LIMIT: Duration = Duration::from_secs(25);
const TOPIC: i64 = 501;
const ANSWERED: &str = "Already answered.";
const EXPIRED: &str = "This prompt expired. Claude asks in the terminal.";
const NAME: &str = "t21b";
const Q1: &str = "Which database?";
const Q2: &str = "Which cache?";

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

fn rig_with(expiry_ms: Option<&str>, body: impl FnOnce(&Rig)) {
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
    if let Some(ms) = expiry_ms {
        sb = sb.with_env("LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS", ms);
    }
    let config = "telegram:\n  enabled: true\n  poll: true\n  permission_cards: true\n  user_id: 11\n  chat_id: 22\n";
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

fn tap(r: &Rig, message: i64, data: &str) {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": message, "message_thread_id": TOPIC, "is_topic_message": true, "chat": {"id": 22}});
    let q = json!({"id": format!("cq{id}"), "from": {"id": 11, "is_bot": false}, "data": data, "message": m});
    push(r.fake, &[json!({"update_id": id, "callback_query": q})]);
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

fn finish(h: Hook) -> (Option<i32>, String) {
    let start = Instant::now();
    while !h.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(40), "the hook did not return");
        std::thread::sleep(Duration::from_millis(50));
    }
    h.join().unwrap()
}

fn question(text: &str, multi: bool) -> Value {
    let options = json!([{"label": "A", "description": "da"}, {"label": "B", "description": "db"}]);
    json!({"question": text, "header": "H", "multiSelect": multi, "options": options})
}

fn event(r: &Rig, questions: &Value) -> Value {
    let input = json!({"questions": questions});
    json!({"hook_event_name": "PreToolUse", "session_id": r.t.sid, "tool_name": "AskUserQuestion", "tool_input": input})
}

/// Runs the real `lobstah hook` for a question call in a thread.
fn start<'s, 'e: 's>(r: &'s Rig<'e>, s: &'s Scope<'s, 'e>, questions: &Value) -> Hook<'s> {
    let payload = event(r, questions);
    let name = format!("q{}", HOOKS.fetch_add(1, Ordering::SeqCst));
    s.spawn(move || r.sb.hook_stdout(&name, &r.t.id, &r.t.runtime_id, &payload).unwrap())
}

/// The next sendMessage replies carry this message id: the card, or the line that goes before it.
fn next_ids(r: &Rig, message: i64, times: u32) {
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    for _ in 0..times {
        r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    }
}

/// Waits for the card at this position and returns it.
fn card_at(r: &Rig, n: usize) -> Value {
    poll("the card", || cards(r.fake).get(n).cloned())
}

fn buttons(card: &Value) -> Vec<String> {
    let rows = card["reply_markup"]["inline_keyboard"].as_array().unwrap();
    rows.iter()
        .flat_map(|row| row.as_array().unwrap().iter().map(|b| b["callback_data"].as_str().unwrap().to_owned()))
        .collect()
}

fn clears(r: &Rig, message: i64) -> usize {
    bodies(r.fake, "editMessageReplyMarkup").iter().filter(|b| b["message_id"] == message).count()
}

fn lines(r: &Rig, text: &str) -> usize {
    bodies(r.fake, "sendMessage").iter().filter(|b| b["text"] == text).count()
}

fn hook_stop(r: &Rig) {
    hook(r.sb, &r.t, &json!({"hook_event_name": "Stop", "session_id": r.t.sid}));
}

/// Opens a call of two questions, answers the first with button 1 and returns the hook, the data of card 1 and card 2.
fn first_answered<'s, 'e: 's>(r: &'s Rig<'e>, s: &'s Scope<'s, 'e>, qs: &Value) -> (Hook<'s>, Vec<String>, Value) {
    next_ids(r, 7101, 1);
    let hook = start(r, s, qs);
    let one = card_at(r, 0);
    let data = buttons(&one);
    next_ids(r, 7102, 2);
    tap(r, 7101, &data[1]);
    let two = card_at(r, 1);
    (hook, data, two)
}

#[test]
fn m1_two_questions_are_asked_one_after_the_other_and_answered_together() {
    rig_with(None, |r| {
        std::thread::scope(|s| {
            let qs = json!([question(Q1, false), question(Q2, false)]);
            next_ids(r, 7101, 1);
            let hook = start(r, s, &qs);
            let one = card_at(r, 0);
            assert!(one["text"].as_str().unwrap().contains(Q1));
            std::thread::sleep(Duration::from_millis(1500));
            assert_eq!(cards(r.fake).len(), 1, "card 2 must wait for the answer to card 1");
            next_ids(r, 7102, 2);
            tap(r, 7101, &buttons(&one)[1]);
            let two = card_at(r, 1);
            assert!(two["text"].as_str().unwrap().contains(Q2));
            tap(r, 7102, &buttons(&two)[0]);
            let (code, out) = finish(hook);
            assert_eq!(code, Some(0));
            let input = json!({"questions": qs, "answers": {Q1: "B", Q2: "A"}});
            let want = json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "allow", "updatedInput": input}});
            assert_eq!(out.trim_end(), want.to_string());
        });
    });
}

#[test]
fn m2_the_second_card_shows_its_place() {
    rig_with(None, |r| {
        std::thread::scope(|s| {
            let qs = json!([question(Q1, false), question(Q2, false)]);
            let (hook, _data, two) = first_answered(r, s, &qs);
            assert!(two["text"].as_str().unwrap().contains("Question 2 of 2"));
            hook_stop(r);
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
        });
    });
}

#[test]
fn m3_a_multi_select_question_opens_no_card() {
    rig_with(None, |r| {
        std::thread::scope(|s| {
            next_ids(r, 7301, 1);
            let hook = start(r, s, &json!([question(Q1, false), question(Q2, true)]));
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            settle();
            assert!(cards(r.fake).is_empty());
        });
    });
}

#[test]
fn m4_an_expired_second_card_gives_no_answer_and_loses_its_buttons() {
    rig_with(Some("2000"), |r| {
        std::thread::scope(|s| {
            let qs = json!([question(Q1, false), question(Q2, false)]);
            let (hook, _data, _two) = first_answered(r, s, &qs);
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            poll("the clear of card 2", || (clears(r, 7102) >= 1).then_some(()));
            poll("the expiry line", || (lines(r, EXPIRED) >= 1).then_some(()));
            std::thread::sleep(Duration::from_millis(2500));
            assert_eq!(clears(r, 7102), 1);
            assert_eq!(lines(r, EXPIRED), 1);
            assert_eq!(cards(r.fake).len(), 2);
        });
    });
}

#[test]
fn m5_five_questions_open_no_card() {
    rig_with(None, |r| {
        std::thread::scope(|s| {
            next_ids(r, 7501, 1);
            let five: Vec<Value> = (0..5).map(|n| question(&format!("Question text {n}?"), false)).collect();
            let hook = start(r, s, &json!(five));
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            settle();
            assert!(cards(r.fake).is_empty());
        });
    });
}

#[test]
fn m6_a_tap_on_card_1_after_the_call_ended_is_already_answered() {
    rig_with(None, |r| {
        std::thread::scope(|s| {
            let qs = json!([question(Q1, false), question(Q2, false)]);
            let (hook, data, _two) = first_answered(r, s, &qs);
            hook_stop(r);
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            tap(r, 7101, &data[0]);
            let got = wait_answers(r, 2);
            assert_eq!(got[1], ANSWERED);
            settle();
            assert_eq!(cards(r.fake).len(), 2);
            assert_eq!(answers(r.fake).len(), 2);
        });
    });
}
