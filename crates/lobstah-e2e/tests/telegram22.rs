//! Stage 47: a card that waits for a tap moves to the terminal when someone becomes active there.
//! A tmux wrapper in the sandbox answers `list-clients` from a file. The token and the secret are made-up.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(25);
const TOPIC: i64 = 501;
const ANSWERED: &str = "Already answered.";
const NAME: &str = "t22";
const MOVED: &str = "This prompt moved to the terminal, where someone is active. Answer it there.";
const CLOSED: &str = "No longer waiting for an answer here. Check the terminal.";
const ON: &str = "telegram:\n  enabled: true\n  poll: true\n  permission_cards: true\n  user_id: 11\n  chat_id: 22\n";
const WINDOW: &str = "recovery:\n  terminal_presence: 60\n";
const OFF: &str = "recovery:\n  terminal_presence: 0\n";

static NEXT: AtomicI64 = AtomicI64::new(2200);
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

type Hook<'s> = ScopedJoinHandle<'s, (Option<i32>, String)>;

fn now_s() -> i64 {
    i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()).unwrap()
}

/// Puts a `tmux` script in front of the real one. `list-clients` prints `clients.out`.
fn wrap_tmux(sb: &Sandbox) {
    let link = sb.root().join("p").join("tmux");
    let real = std::fs::read_link(&link).unwrap();
    std::fs::remove_file(&link).unwrap();
    let root = sb.root().display();
    let script = format!(
        "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = list-clients ]; then\n    while read -r line; do printf '%s\\n' \"$line\"; done < {root}/clients.out 2>/dev/null\n    exit 0\n  fi\ndone\nexec {} \"$@\"\n",
        real.display()
    );
    std::fs::write(&link, script).unwrap();
    std::fs::set_permissions(&link, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn activity(sb: &Sandbox, at: i64) {
    std::fs::write(sb.root().join("clients.out"), format!("{at}\n")).unwrap();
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

fn rig(presence: &str, body: impl FnOnce(&Rig)) {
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
    let sb = common::sandbox(&bin)
        .with_telegram_api_base(&fake.base())
        .with_telegram_backoff_ms(100)
        .with_env("LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS", "20000");
    std::fs::write(sb.root().join("c").join("config.yaml"), format!("{ON}{presence}")).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    wrap_tmux(&sb);
    let _daemon = common::started(&sb);
    let t = started(&sb);
    poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    body(&Rig { fake: &fake, sb: &sb, t });
}

fn view(sb: &Sandbox, id: &str) -> Option<Value> {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    r["tasks"].as_array()?.iter().find(|t| t["id"] == id).cloned()
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    view(sb, id).and_then(|v| v[k].as_str().map(str::to_owned)).unwrap_or_default()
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
    let start = json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"});
    assert_eq!(sb.hook(&t.id, &t.runtime_id, &start).unwrap(), Some(0));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    t
}

fn bodies(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn answers(fake: &FakeBot) -> Vec<String> {
    bodies(fake, "answerCallbackQuery").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

fn wait_answers(r: &Rig, n: usize) -> Vec<String> {
    poll("the answers", || (answers(r.fake).len() >= n).then(|| answers(r.fake)))
}

fn tap(r: &Rig, message: i64, data: &str) {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": message, "message_thread_id": TOPIC, "is_topic_message": true, "chat": {"id": 22}});
    let q = json!({"id": format!("cq{id}"), "from": {"id": 11, "is_bot": false}, "data": data, "message": m});
    let body = json!({"ok": true, "result": [{"update_id": id, "callback_query": q}]}).to_string();
    r.fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn cards(fake: &FakeBot) -> Vec<Value> {
    bodies(fake, "sendMessage").into_iter().filter(|b| b["text"].as_str().unwrap().starts_with("Claude asks")).collect()
}

/// Runs the real `lobstah hook` for a permission request in a thread. Returns it, the card and its callback data.
fn ask<'s, 'e: 's>(
    r: &'s Rig<'e>,
    s: &'s Scope<'s, 'e>,
    message: i64,
    command: &str,
) -> (Hook<'s>, Value, Vec<String>) {
    let before = cards(r.fake).len();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    let input = json!({"command": command, "description": "do not show this"});
    let payload = json!({"hook_event_name": "PermissionRequest", "session_id": r.t.sid, "tool_name": "Bash", "tool_input": input});
    let name = format!("q{}", HOOKS.fetch_add(1, Ordering::SeqCst));
    let handle = s.spawn(move || r.sb.hook_stdout(&name, &r.t.id, &r.t.runtime_id, &payload).unwrap());
    let card = poll("the card", || cards(r.fake).get(before).cloned());
    std::thread::sleep(Duration::from_millis(400));
    let rows = card["reply_markup"]["inline_keyboard"].as_array().unwrap();
    let data = rows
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

/// The edits that removed the buttons of one message.
fn clears(r: &Rig, message: i64) -> usize {
    bodies(r.fake, "editMessageReplyMarkup").iter().filter(|b| b["message_id"] == message).count()
}

/// The topic lines with this exact text.
fn lines(r: &Rig, text: &str) -> Vec<Value> {
    bodies(r.fake, "sendMessage").into_iter().filter(|b| b["text"] == text).collect()
}

fn settle() {
    std::thread::sleep(Duration::from_millis(2500));
}

/// A card is open: the last tap data is the allow button.
fn open_card<'s, 'e: 's>(r: &'s Rig<'e>, s: &'s Scope<'s, 'e>, message: i64) -> (Hook<'s>, Vec<String>) {
    let (hook, _card, data) = ask(r, s, message, "ls");
    (hook, data)
}

#[test]
fn o1_activity_after_the_card_hands_it_over_with_no_decision() {
    rig(WINDOW, |r| {
        std::thread::scope(|s| {
            let (hook, _data) = open_card(r, s, 7101);
            activity(r.sb, now_s() + 3);
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            poll("the clear", || (clears(r, 7101) >= 1).then_some(()));
            poll("the hand-over line", || lines(r, MOVED).first().cloned());
            settle();
            assert_eq!(clears(r, 7101), 1);
            assert_eq!(lines(r, MOVED).len(), 1);
            assert!(lines(r, CLOSED).is_empty());
        });
    });
}

#[test]
fn o2_old_activity_keeps_the_card_open_and_a_tap_allows() {
    rig(WINDOW, |r| {
        activity(r.sb, now_s() - 1000);
        std::thread::scope(|s| {
            let (hook, data) = open_card(r, s, 7102);
            std::thread::sleep(Duration::from_secs(3));
            assert!(!hook.is_finished(), "the card must stay open");
            assert_eq!(clears(r, 7102), 0);
            tap(r, 7102, &data[0]);
            let (code, out) = finish(hook);
            assert_eq!(code, Some(0));
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), allow_json());
            assert!(lines(r, MOVED).is_empty());
        });
    });
}

#[test]
fn o3_presence_off_keeps_the_card_when_activity_appears() {
    rig(OFF, |r| {
        std::thread::scope(|s| {
            let (hook, data) = open_card(r, s, 7103);
            activity(r.sb, now_s() + 3);
            std::thread::sleep(Duration::from_secs(3));
            assert!(!hook.is_finished(), "the card must stay open");
            assert_eq!(clears(r, 7103), 0);
            tap(r, 7103, &data[0]);
            let (code, out) = finish(hook);
            assert_eq!(code, Some(0));
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), allow_json());
            assert!(lines(r, MOVED).is_empty());
        });
    });
}

#[test]
fn o4_a_tap_after_the_hand_over_is_already_answered_with_no_decision() {
    rig(WINDOW, |r| {
        std::thread::scope(|s| {
            let (hook, data) = open_card(r, s, 7104);
            activity(r.sb, now_s() + 3);
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            poll("the hand-over line", || lines(r, MOVED).first().cloned());
            tap(r, 7104, &data[0]);
            assert_eq!(wait_answers(r, 1), [ANSWERED]);
            settle();
            assert_eq!(answers(r.fake), [ANSWERED]);
            assert_eq!(lines(r, MOVED).len(), 1);
        });
    });
}
