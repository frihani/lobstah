//! Stage 41: the typing indicator and the command menu, against a fake Bot API on loopback.
//! The token and every text are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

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
const TRUE: &str = r#"{"ok":true,"result":true}"#;
const FAIL: &str = r#"{"ok":false,"error_code":500,"description":"fake failure"}"#;
const SLOW: &str = r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":7}}"#;
const LIMIT: Duration = Duration::from_secs(20);
const MENU: [&str; 16] = [
    "tasks", "new", "status", "done", "archive", "reopen", "stop", "esc", "rename", "run", "help", "model", "clear",
    "compact", "context", "cost",
];
const NEVER: [&str; 12] =
    ["delete", "purge", "restart", "star", "unstar", "recover", "exit", "quit", "login", "logout", "resume", "start"];

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

fn topic(thread: i64) -> Reply {
    Reply::new("createForumTopic", 200, &format!(r#"{{"ok":true,"result":{{"message_thread_id":{thread}}}}}"#)).times(1)
}

fn base_script(topics: &[i64], extra: Vec<Reply>) -> Vec<Reply> {
    let mut script = extra; // no-mut: the fixed replies follow the extra ones
    script.extend(topics.iter().map(|t| topic(*t)));
    script.push(Reply::new("editForumTopic", 200, TRUE));
    script.push(Reply::new("getMe", 200, ME));
    script.push(Reply::new("getUpdates", 200, EMPTY).held(300));
    script
}

fn rig(script: Vec<Reply>, poll_on: bool, body: impl FnOnce(&Sandbox, &FakeBot)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let config = format!("telegram:\n  enabled: true\n  poll: {poll_on}\n  user_id: 11\n  chat_id: 22\n");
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

fn started(sb: &Sandbox, name: &str) -> Task {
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
    t
}

fn work(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "go"}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

fn calls_of(fake: &FakeBot, method: &str) -> Vec<lobstah_e2e::Call> {
    fake.calls().into_iter().filter(|c| c.method == method).collect()
}

fn count(fake: &FakeBot, method: &str) -> usize {
    calls_of(fake, method).len()
}

fn bodies(fake: &FakeBot, method: &str) -> Vec<Value> {
    calls_of(fake, method).iter().map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn wait_topic(fake: &FakeBot) {
    poll("a topic", || (count(fake, "createForumTopic") >= 1).then_some(()));
}

/// The number of `sendChatAction` calls does not change during `secs` seconds.
fn quiet_for(fake: &FakeBot, secs: u64) {
    std::thread::sleep(Duration::from_millis(1200));
    let n = count(fake, "sendChatAction");
    std::thread::sleep(Duration::from_secs(secs));
    assert_eq!(count(fake, "sendChatAction"), n);
}

fn names(body: &Value) -> Vec<String> {
    body["commands"].as_array().unwrap().iter().map(|c| c["command"].as_str().unwrap().to_owned()).collect()
}

fn texts(fake: &FakeBot) -> Vec<String> {
    bodies(fake, "sendMessage").iter().map(|b| b["text"].as_str().unwrap_or_default().to_owned()).collect()
}

#[test]
fn t1_a_working_turn_gets_typing_in_its_topic_and_the_call_is_refreshed() {
    rig(base_script(&[501], vec![]), true, |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, "t1");
        wait_topic(fake);
        let from = Instant::now();
        work(sb, &t);
        let seen = poll("two chat actions", || {
            let after: Vec<_> = calls_of(fake, "sendChatAction").into_iter().filter(|c| c.at > from).collect();
            (after.len() >= 2).then_some(after)
        });
        for c in &seen {
            let b: Value = serde_json::from_str(&c.body).unwrap();
            assert_eq!(
                (b["action"].as_str(), b["chat_id"].as_i64(), b["message_thread_id"].as_i64()),
                (Some("typing"), Some(22), Some(501))
            );
        }
        let gap = seen[1].at.duration_since(seen[0].at);
        assert!(gap >= Duration::from_millis(3000) && gap <= Duration::from_secs(8), "{gap:?}");
    });
}

#[test]
fn t2_the_indicator_stops_after_the_turn_ends() {
    rig(base_script(&[501], vec![]), true, |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, "t2");
        wait_topic(fake);
        work(sb, &t);
        poll("a chat action", || (count(fake, "sendChatAction") >= 1).then_some(()));
        hook(sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "fin"}));
        poll("WAITING", || (field(sb, &t.id, "turn") == "WAITING").then_some(()));
        quiet_for(fake, 6);
    });
}

#[test]
fn t3_a_task_with_no_topic_gets_none() {
    let fail = Reply::new("createForumTopic", 500, FAIL).times(20);
    // Twenty failures at a 100 ms base wait far longer than the 4.5 s check, so no topic exists in the window.
    rig(base_script(&[501], vec![fail]), true, |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, "t3");
        work(sb, &t);
        std::thread::sleep(Duration::from_millis(4500));
        let made = count(fake, "createForumTopic");
        assert!((1..=20).contains(&made), "no topic call, or one got past the failures: {made}");
        assert_eq!(count(fake, "sendChatAction"), 0);
    });
}

#[test]
fn t3_a_done_task_gets_none() {
    rig(base_script(&[501], vec![]), true, |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, "t3d");
        wait_topic(fake);
        work(sb, &t);
        poll("a chat action", || (count(fake, "sendChatAction") >= 1).then_some(()));
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        quiet_for(fake, 5);
    });
}

#[test]
fn t4_m4_with_polling_off_there_is_no_indicator_and_no_menu() {
    rig(base_script(&[501], vec![]), false, |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, "t4");
        work(sb, &t);
        std::thread::sleep(Duration::from_secs(5));
        assert_eq!((count(fake, "sendChatAction"), count(fake, "setMyCommands")), (0, 0));
        assert!(fake.calls().is_empty(), "{:?}", fake.calls().iter().map(|c| c.method.clone()).collect::<Vec<_>>());
    });
}

#[test]
fn t5_a_failing_chat_action_never_blocks_a_real_message_and_makes_no_row() {
    let fail = Reply::new("sendChatAction", 500, FAIL);
    rig(base_script(&[501], vec![fail]), true, |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, "t5");
        wait_topic(fake);
        work(sb, &t);
        poll("a failed chat action", || (count(fake, "sendChatAction") >= 1).then_some(()));
        hook(sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "reply five"}));
        poll("the reply", || texts(fake).iter().any(|x| x.contains("reply five")).then_some(()));
        std::thread::sleep(Duration::from_millis(800));
        assert!(texts(fake).iter().all(|x| !x.contains("typing")), "{:?}", texts(fake));
    });
}

#[test]
fn t5_a_429_backs_off_for_retry_after_and_a_real_message_is_not_delayed() {
    let slow = Reply::new("sendChatAction", 429, SLOW).times(1);
    rig(base_script(&[501], vec![slow]), true, |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, "t5b");
        wait_topic(fake);
        work(sb, &t);
        let first = poll("the 429 call", || calls_of(fake, "sendChatAction").first().map(|c| c.at));
        let stop = Instant::now();
        hook(sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "reply six"}));
        poll("the reply", || texts(fake).iter().any(|x| x.contains("reply six")).then_some(()));
        assert!(stop.elapsed() < Duration::from_secs(4), "{:?}", stop.elapsed());
        // The turn is over, so the next call comes only if a later WORKING turn asks for it.
        work(sb, &t);
        let second = poll("the call after the quiet time", || calls_of(fake, "sendChatAction").get(1).map(|c| c.at));
        let gap = second.duration_since(first);
        assert!(gap >= Duration::from_millis(6700), "{gap:?}");
    });
}

#[test]
fn m1_the_menu_is_set_once_per_scope_with_the_wanted_commands() {
    rig(base_script(&[], vec![]), true, |_sb, fake| {
        let _d = common::started(_sb);
        poll("the menu", || (count(fake, "setMyCommands") >= 2).then_some(()));
        std::thread::sleep(Duration::from_millis(800));
        let sent = bodies(fake, "setMyCommands");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["scope"]["type"], "all_private_chats");
        assert_eq!(sent[1]["scope"]["type"], "default");
        for b in &sent {
            assert_eq!(names(b), MENU);
            assert!(names(b).iter().all(|n| !NEVER.contains(&n.as_str())));
            let texts = b["commands"].as_array().unwrap();
            assert!(texts.iter().all(|c| (1..=256).contains(&c["description"].as_str().unwrap().chars().count())));
        }
        assert_eq!(count(fake, "deleteMyCommands"), 0);
    });
}

#[test]
fn m2_a_second_start_sets_the_same_menu_again() {
    rig(base_script(&[], vec![]), true, |sb, fake| {
        let d = common::started(sb);
        poll("the menu", || (count(fake, "setMyCommands") >= 2).then_some(()));
        d.stop().unwrap();
        let _again = common::started(sb);
        poll("the second menu", || (count(fake, "setMyCommands") >= 4).then_some(()));
        std::thread::sleep(Duration::from_millis(800));
        let sent = bodies(fake, "setMyCommands");
        assert_eq!(sent.len(), 4);
        assert_eq!((&sent[0], &sent[1]), (&sent[2], &sent[3]));
    });
}

#[test]
fn m3_a_failing_menu_call_does_not_stop_polling() {
    let fail = Reply::new("setMyCommands", 500, FAIL);
    rig(base_script(&[], vec![fail]), true, |sb, fake| {
        let _d = common::started(sb);
        poll("the menu call", || (count(fake, "setMyCommands") >= 1).then_some(()));
        let upd = json!({"update_id": 7001, "message": {"message_id": 7001, "text": "/help",
            "from": {"id": 11, "is_bot": false}, "chat": {"id": 22}}});
        let body = json!({"ok": true, "result": [upd]}).to_string();
        fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
        poll("the help reply", || texts(fake).iter().any(|x| x.contains("General: /tasks")).then_some(()));
        assert_eq!(count(fake, "setMyCommands"), 1);
        let logs = std::fs::read_dir(sb.root()).unwrap().flatten();
        let logs = logs.filter(|e| e.file_name().to_string_lossy().starts_with("daemon"));
        let text: String = logs.map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect();
        assert!(text.contains("the telegram command menu could not be set"), "{text}");
    });
}
