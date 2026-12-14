//! The star of a task: `/star` and `/unstar` in its topic, against a fake Bot API on loopback.
//! The token, the ids and every text are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

static NEXT: AtomicI64 = AtomicI64::new(100);
const WITH_STAR: &str = r#"{"ok":true,"result":[{"emoji":"⚡️","custom_emoji_id":"icon-working"},{"emoji":"⭐️","custom_emoji_id":"icon-star"}]}"#;
const STARRED: &str = "Starred. The icon stays on \u{2B50}\u{FE0F} until you /unstar.";
const THREAD: i64 = 501;

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(25);
const STICKERS: &str = "getForumTopicIconStickers";

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

fn script(extra: Vec<Reply>) -> Vec<Reply> {
    let mut script = extra; // no-mut: the fixed replies follow the extra ones
    let made = r#"{"ok":true,"result":{"message_thread_id":501}}"#;
    script.push(Reply::new("createForumTopic", 200, made).times(1));
    script.push(Reply::new("getMe", 200, ME));
    script.push(Reply::new("getUpdates", 200, EMPTY).held(300));
    script
}

fn rig(script: Vec<Reply>, body: impl FnOnce(&Sandbox, &FakeBot)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let config = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    body(&sb, &fake);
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

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    let found = r["tasks"].as_array().and_then(|l| l.iter().find(|t| t["id"] == id).cloned());
    found.and_then(|v| v[k].as_str().map(str::to_owned)).unwrap_or_default()
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

fn started(sb: &Sandbox, fake: &FakeBot, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || Some(field(sb, &id, "claude_session_id")).filter(|s| !s.is_empty()));
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let t = Task { id, runtime_id: at["runtime_id"].as_str().unwrap().to_owned(), sid };
    poll("the fake claude", || {
        let log = std::fs::read_to_string(sb.root().join("claude-argv.log")).unwrap_or_default();
        (log.matches("---").count() >= 1).then_some(())
    });
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    poll("a topic", || (count(fake, "createForumTopic") >= 1).then_some(()));
    t
}

fn count(fake: &FakeBot, method: &str) -> usize {
    fake.calls().iter().filter(|c| c.method == method).count()
}

/// The `editForumTopic` bodies that carry an icon parameter, in call order.
fn icon_bodies(fake: &FakeBot) -> Vec<Value> {
    let all = fake.calls().into_iter().filter(|c| c.method == "editForumTopic");
    all.map(|c| serde_json::from_str::<Value>(&c.body).unwrap())
        .filter(|b| b.get("icon_custom_emoji_id").is_some())
        .collect()
}

fn icons(fake: &FakeBot) -> Vec<String> {
    icon_bodies(fake).iter().map(|b| b["icon_custom_emoji_id"].as_str().unwrap().to_owned()).collect()
}

fn wait_icons(fake: &FakeBot, want: &[&str]) {
    poll("the icon calls", || (icons(fake) == want).then_some(()));
}

/// Every `sendMessage` text in the task topic.
fn said(fake: &FakeBot) -> Vec<String> {
    let sends = fake.calls().into_iter().filter(|c| c.method == "sendMessage");
    let bodies = sends.map(|c| serde_json::from_str::<Value>(&c.body).unwrap());
    bodies
        .filter(|b| b["message_thread_id"].as_i64() == Some(THREAD))
        .map(|b| b["text"].as_str().unwrap().to_owned())
        .collect()
}

fn update(user: i64, text: &str) -> Value {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let from = json!({"id": user, "is_bot": false});
    let m = json!({"message_id": id, "text": text, "from": from, "chat": {"id": 22}, "message_thread_id": THREAD, "is_topic_message": true});
    json!({"update_id": id, "message": m})
}

fn push(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn stickers() -> Vec<Reply> {
    vec![Reply::new(STICKERS, 200, WITH_STAR)]
}

#[test]
fn s1_star_sets_the_star_icon_and_unstar_restores_the_state_icon() {
    rig(script(stickers()), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "s1");
        push(fake, &[update(11, "/star")]);
        poll("the star reply", || said(fake).contains(&STARRED.to_owned()).then_some(()));
        wait_icons(fake, &["icon-star"]);
        assert!(!field(sb, &t.id, "starred_at").is_empty());
        push(fake, &[update(11, "/unstar")]);
        poll("the unstar reply", || said(fake).contains(&"Unstarred.".to_owned()).then_some(()));
        wait_icons(fake, &["icon-star", ""]);
        assert!(field(sb, &t.id, "starred_at").is_empty());
        assert_eq!(field(sb, &t.id, "lifecycle"), "OPEN");
    });
}

#[test]
fn s2_a_foreign_sender_cannot_star_a_task() {
    rig(script(stickers()), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "s2");
        push(fake, &[update(12, "/star"), update(11, "/status")]);
        poll("the status reply", || said(fake).iter().any(|s| s.starts_with("State ")).then_some(()));
        assert!(!said(fake).contains(&STARRED.to_owned()));
        assert!(icons(fake).is_empty(), "{:?}", icons(fake));
        assert!(field(sb, &t.id, "starred_at").is_empty());
    });
}
