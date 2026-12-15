//! A text to an open task with no live Claude queues, resumes the stored session and reaches Claude once.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.
#![expect(clippy::unwrap_used, reason = "tests may unwrap")]
mod common;
use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(25);
const TOPIC: i64 = 501;
const RESTARTING: &str = "Restarting Claude for this task.";
const TEXT: &str = "please continue with step two";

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
    let t = r["tasks"].as_array().unwrap().iter().find(|t| t["id"] == id).cloned().unwrap();
    t[k].as_str().unwrap_or_default().to_owned()
}

fn launches(sb: &Sandbox) -> usize {
    let text = std::fs::read_to_string(sb.root().join("claude-argv.log")).unwrap_or_default();
    text.matches("---\n").count()
}

fn texts(fake: &FakeBot) -> Vec<String> {
    let sent = fake.calls().into_iter().filter(|c| c.method == "sendMessage");
    sent.map(|c| serde_json::from_str::<Value>(&c.body).unwrap()["text"].as_str().unwrap().to_owned()).collect()
}

fn send_in_topic(fake: &FakeBot, id: i64, text: &str) {
    let m = json!({
        "message_id": id, "text": text, "from": {"id": 11, "is_bot": false}, "chat": {"id": 22},
        "message_thread_id": TOPIC, "is_topic_message": true
    });
    let body = json!({"ok": true, "result": [{"update_id": id, "message": m}]}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

#[test]
fn a_text_to_a_stopped_open_task_restarts_claude_and_reaches_it_once() {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let script = vec![
        Reply::new("createForumTopic", 200, r#"{"ok":true,"result":{"message_thread_id":501}}"#).times(1),
        Reply::new("getMe", 200, ME),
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
    let _daemon = common::started(&sb);
    let cwd = sb.root().join("w").join("t23");
    std::fs::create_dir_all(&cwd).unwrap();
    let made = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = made["task_id"].as_str().unwrap().to_owned();
    let runtime = sb.rpc("task.attach", &json!({"selector": id})).unwrap()["runtime_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || Some(field(&sb, &id, "claude_session_id")).filter(|s| !s.is_empty()));
    poll("the fake claude", || (launches(&sb) >= 1).then_some(()));
    let start = json!({"hook_event_name": "SessionStart", "session_id": sid, "source": "startup"});
    assert_eq!(sb.hook(&id, &runtime, &start).unwrap(), Some(0));
    poll("LIVE", || (field(&sb, &id, "runtime") == "LIVE").then_some(()));
    poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    sb.rpc("task.stop", &json!({"selector": id})).unwrap();
    poll("the runtime gone", || (!["LIVE", "STARTING"].contains(&field(&sb, &id, "runtime").as_str())).then_some(()));
    send_in_topic(&fake, 900, TEXT);
    poll(RESTARTING, || texts(&fake).iter().any(|t| t == RESTARTING).then_some(()));
    poll("the resumed launch", || (launches(&sb) >= 2).then_some(()));
    let again = sb.rpc("task.attach", &json!({"selector": id})).unwrap()["runtime_id"].as_str().unwrap().to_owned();
    let resumed = json!({"hook_event_name": "SessionStart", "session_id": sid, "source": "resume"});
    assert_eq!(sb.hook(&id, &again, &resumed).unwrap(), Some(0));
    let log = sb.root().join("claude-input-t23.log");
    poll("the text in Claude", || std::fs::read_to_string(&log).ok().filter(|s| s.contains(TEXT)));
    std::thread::sleep(Duration::from_secs(2));
    let got = std::fs::read_to_string(&log).unwrap();
    assert_eq!(got.matches(TEXT).count(), 1, "{got:?}");
    assert_eq!(launches(&sb), 2);
    let said = texts(&fake);
    assert_eq!(said.iter().filter(|t| *t == RESTARTING).count(), 1);
    assert!(!said.iter().any(|t| t.contains(TEXT)), "{said:?}");
}
