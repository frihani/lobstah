//! Stage 42: displayed assistant messages are mirrored as the turn runs, against a fake Bot API on loopback.
//! The token and every text are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Call, Daemon, FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const FAIL: &str = r#"{"ok":false,"error_code":500,"description":"fake failure"}"#;
const LIMIT: Duration = Duration::from_secs(20);

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

fn bot(topic_fails: bool) -> FakeBot {
    let topic = r#"{"ok":true,"result":{"message_thread_id":501}}"#;
    let create = if topic_fails {
        Reply::new("createForumTopic", 500, FAIL).times(20)
    } else {
        Reply::new("createForumTopic", 200, topic).times(1)
    };
    FakeBot::start(vec![create, Reply::new("getUpdates", 200, EMPTY).held(300)]).unwrap()
}

fn rig(fake: &FakeBot) -> Option<Sandbox> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return None;
    }
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let config = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    Some(sb)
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

/// A task with a live fake claude and a working turn.
fn started(sb: &Sandbox, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || Some(field(sb, &id, "claude_session_id")).filter(|s| !s.is_empty()));
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let t = Task { id, runtime_id: at["runtime_id"].as_str().unwrap().to_owned(), sid };
    poll("the fake claude", || {
        std::fs::read_to_string(sb.root().join("claude-argv.log")).is_ok_and(|l| l.contains("---")).then_some(())
    });
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    hook(sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "go"}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
    t
}

fn flush(t: &Task, message: &str, index: u64, last: bool, delta: &str) -> Value {
    json!({"hook_event_name": "MessageDisplay", "session_id": t.sid, "turn_id": "t1", "message_id": message,
        "index": index, "final": last, "delta": delta})
}

/// One whole message in one flush.
fn show(sb: &Sandbox, t: &Task, message: &str, text: &str) {
    hook(sb, t, &flush(t, message, 0, true, text));
}

fn stop(sb: &Sandbox, t: &Task, reply: &str) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": reply}));
}

fn sends(fake: &FakeBot) -> Vec<Call> {
    fake.calls().into_iter().filter(|c| c.method == "sendMessage").collect()
}

fn texts(fake: &FakeBot) -> Vec<String> {
    let body = |c: &Call| serde_json::from_str::<Value>(&c.body).unwrap();
    sends(fake).iter().map(|c| body(c)["text"].as_str().unwrap().to_owned()).collect()
}

fn wait_count(fake: &FakeBot, n: usize) {
    poll("the messages", || (sends(fake).len() >= n).then_some(()));
}

/// A rig with a topic, a daemon and a working task, then `body`.
fn with_topic(body: impl FnOnce(&Sandbox, &FakeBot, &Task)) {
    let fake = bot(false);
    let Some(sb) = rig(&fake) else { return };
    let _d = common::started(&sb);
    let t = started(&sb, "t17");
    poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    body(&sb, &fake, &t);
}

#[test]
fn d1_two_displayed_messages_then_a_stop_with_the_second_send_exactly_two() {
    with_topic(|sb, fake, t| {
        show(sb, t, "m1", "first message");
        show(sb, t, "m2", "second message");
        stop(sb, t, "second message");
        wait_count(fake, 2);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(texts(fake), ["first message", "second message"]);
        assert_eq!(field(sb, &t.id, "turn"), "WAITING");
    });
}

#[test]
fn d1b_a_message_in_flushes_that_arrive_out_of_order_is_sent_once_whole() {
    with_topic(|sb, fake, t| {
        hook(sb, t, &flush(t, "m1", 2, true, ""));
        hook(sb, t, &flush(t, "m1", 0, false, "one "));
        std::thread::sleep(Duration::from_millis(500));
        assert!(sends(fake).is_empty());
        hook(sb, t, &flush(t, "m1", 1, false, "two"));
        wait_count(fake, 1);
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(texts(fake), ["one two"]);
        assert_eq!(sends(fake).len(), 1);
        let b: Value = serde_json::from_str(&sends(fake)[0].body).unwrap();
        assert_eq!((b["disable_notification"].as_bool(), b["message_thread_id"].as_i64()), (Some(true), Some(501)));
    });
}

#[test]
fn d2_a_stop_with_no_displayed_message_still_sends_the_reply() {
    with_topic(|sb, fake, t| {
        stop(sb, t, "only at stop");
        wait_count(fake, 1);
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(texts(fake), ["only at stop"]);
    });
}

#[test]
fn d3_a_stop_with_another_text_sends_both_in_order() {
    with_topic(|sb, fake, t| {
        show(sb, t, "m1", "text A");
        wait_count(fake, 1);
        stop(sb, t, "text B");
        wait_count(fake, 2);
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(texts(fake), ["text A", "text B"]);
    });
}

#[test]
fn d4_an_empty_and_a_blank_message_send_nothing() {
    with_topic(|sb, fake, t| {
        show(sb, t, "m1", "");
        show(sb, t, "m2", " \n\t ");
        show(sb, t, "m3", "marker");
        wait_count(fake, 1);
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(texts(fake), ["marker"]);
    });
}

#[test]
fn d4b_a_sub_agent_message_sends_nothing() {
    with_topic(|sb, fake, t| {
        // no-mut: one field is added
        let mut sub = flush(t, "m1", 0, true, "from a sub-agent");
        sub["agent_id"] = json!("agent-1");
        hook(sb, t, &sub);
        show(sb, t, "m2", "marker");
        wait_count(fake, 1);
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(texts(fake), ["marker"]);
    });
}

#[test]
fn d5_a_displayed_secret_is_redacted_in_the_request_body() {
    let raw = format!("AKIA{}", "ABCDEFGH12345678");
    with_topic(|sb, fake, t| {
        show(sb, t, "m1", &format!("key {raw} end"));
        wait_count(fake, 1);
        assert_eq!(texts(fake), ["key [redacted] end"]);
        assert!(fake.calls().iter().all(|c| !c.body.contains(&raw) && !c.path.contains(&raw)));
    });
}

#[test]
fn d6_a_long_displayed_message_is_split_like_a_stop_text() {
    with_topic(|sb, fake, t| {
        show(sb, t, "m1", &format!("{}{}{}", "A".repeat(4096), "B".repeat(4096), "C".repeat(808)));
        wait_count(fake, 3);
        std::thread::sleep(Duration::from_millis(800));
        let got = texts(fake);
        let lens: Vec<usize> = got.iter().map(|t| t.encode_utf16().count()).collect();
        assert_eq!(lens, [4096, 4096, 808]);
        assert!(got[0].starts_with('A') && got[1].starts_with('B') && got[2].starts_with('C'));
    });
}

#[test]
fn d3b_a_stop_with_crlf_line_ends_is_the_same_text_as_the_displayed_one() {
    with_topic(|sb, fake, t| {
        show(sb, t, "m1", "a\nb");
        wait_count(fake, 1);
        stop(sb, t, "a\r\nb");
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(texts(fake), ["a\nb"]);
    });
}

#[test]
fn d7a_a_task_with_no_topic_sends_nothing_and_the_hook_exits_zero() {
    let fake = bot(true);
    let Some(sb) = rig(&fake) else { return };
    let _d = common::started(&sb);
    let t = started(&sb, "d7a");
    show(&sb, &t, "m1", "no topic yet");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(sends(&fake).is_empty());
    assert!(fake.calls().iter().any(|c| c.method == "createForumTopic"));
}

#[test]
fn d7b_a_done_task_with_a_topic_sends_nothing_for_a_displayed_message() {
    with_topic(|sb, fake, t| {
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        // The done action may queue a farewell message and a topic close. Let them go out first.
        std::thread::sleep(Duration::from_millis(1500));
        let before = sends(fake).len();
        show(sb, t, "m2", "after done");
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(sends(fake).len(), before);
        assert!(!texts(fake).iter().any(|x| x == "after done"));
    });
}

#[test]
fn d8_the_hook_exits_zero_with_empty_stdout_when_the_daemon_is_down() {
    let fake = bot(false);
    let Some(sb) = rig(&fake) else { return };
    let d: Daemon = common::started(&sb);
    let t = started(&sb, "d8");
    d.stop().unwrap();
    let (code, out) = sb.hook_stdout_offline("d8", &t.id, &t.runtime_id, &flush(&t, "m1", 0, true, "lost")).unwrap();
    assert_eq!((code, out.as_str()), (Some(0), ""));
}

#[test]
fn d9_the_settings_file_holds_the_display_event_once_also_after_a_second_write() {
    let fake = bot(false);
    let Some(sb) = rig(&fake) else { return };
    let _d = common::started(&sb);
    let path = sb.root().join("c").join("claude-settings.json");
    let count = || {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let groups = v["hooks"]["MessageDisplay"].as_array().unwrap().clone();
        (groups.len(), groups[0]["hooks"].as_array().unwrap().len(), groups[0]["hooks"][0]["args"].clone())
    };
    started(&sb, "d9a");
    assert_eq!(count(), (1, 1, json!(["hook"])));
    started(&sb, "d9b");
    assert_eq!(count(), (1, 1, json!(["hook"])));
}

#[test]
fn d10_a_display_that_arrives_after_the_stop_with_the_same_text_is_sent_once() {
    with_topic(|sb, fake, t| {
        show(sb, t, "m1", "interim");
        stop(sb, t, "final");
        show(sb, t, "m2", "final");
        wait_count(fake, 2);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(texts(fake), ["interim", "final"]);
    });
}
