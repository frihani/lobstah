//! Stage 33, second file: a daemon restart while a card is pending, and no tool input in the daemon log.
//! The token and the secret are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(30);
const TOPIC: i64 = 501;
const ANSWERED: &str = "Already answered.";
const NAME: &str = "t8b";

static NEXT: AtomicI64 = AtomicI64::new(900);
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

fn rig_with(expiry_ms: Option<&str>, body: impl FnOnce(&Rig, &Daemon)) {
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
    let d = common::started(&sb);
    let t = started(&sb);
    poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    body(&Rig { fake: &fake, sb: &sb, t }, &d);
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

/// Every daemon log file of the sandbox, joined.
fn daemon_logs(sb: &Sandbox) -> String {
    let dir = std::fs::read_dir(sb.root()).unwrap();
    let mut names: Vec<_> = dir.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect(); // no-mut: sorted in place
    names.sort();
    names
        .into_iter()
        .filter(|n| n.starts_with("daemon"))
        .map(|n| std::fs::read_to_string(sb.root().join(n)).unwrap_or_default())
        .collect()
}

#[test]
fn b1_a_daemon_restart_ends_the_wait_and_the_old_card_is_dead() {
    rig_with(None, |r, d| {
        std::thread::scope(|s| {
            let (hook, _card, old) = ask(r, s, 6101, "ls");
            assert!(!hook.is_finished());
            d.stop().unwrap();
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            let _again = common::started(r.sb);
            tap(r, 6101, &old[0]);
            assert_eq!(wait_answers(r, 1), [ANSWERED]);
            // Positive signal: a new request after the restart gets a new card, and a tap allows.
            let (hook, _card, fresh) = ask(r, s, 6102, "ls -la");
            assert_ne!(fresh[0], old[0]);
            tap(r, 6102, &fresh[0]);
            let (code, out) = finish(hook);
            assert_eq!(code, Some(0));
            assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), allow_json());
            assert_eq!(wait_answers(r, 2), [ANSWERED, "Allowed once."]);
        });
    });
}

#[test]
fn b2_no_tool_input_is_in_the_daemon_log() {
    rig_with(Some("2500"), |r, _d| {
        let secret = ["sk-", "ant-", "api03-", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMN"].concat();
        let command = format!("curl -H 'x-api-key: {secret}' https://example.test/zebrafruit");
        std::thread::scope(|s| {
            let (allow, card, data) = ask(r, s, 6201, &command);
            let text = card["text"].as_str().unwrap();
            assert!(text.contains("[redacted]") && !text.contains(&secret) && !text.contains("abcdefghij"), "{text}");
            tap(r, 6201, &data[0]);
            assert_eq!(finish(allow).0, Some(0));
            let (deny, _card, data) = ask(r, s, 6202, &command);
            tap(r, 6202, &data[1]);
            assert_eq!(finish(deny).0, Some(0));
            let (expiry, _card, _data) = ask(r, s, 6203, &command);
            let (code, out) = finish(expiry);
            assert_eq!((code, out.as_str()), (Some(0), ""));
        });
        assert_eq!(cards(r.fake).len(), 3);
        assert!(cards(r.fake).iter().all(|c| !c["text"].as_str().unwrap().contains(&secret)));
        assert!(r.fake.calls().iter().all(|c| !c.body.contains(&secret)));
        let log = daemon_logs(r.sb);
        assert!(!log.is_empty(), "the daemon log is empty");
        assert!(!log.contains(&secret) && !log.contains("abcdefghij") && !log.contains("zebrafruit"), "{log}");
    });
}
