//! The needs-you icon, and a failing icon edit on one topic (a permanent 400, a transient 500).
//! The token, the ids and every text are made-up.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
/// The classifier maps a 400 with `TOPIC_ID_INVALID` to `Class::TopicGone` (`TOPIC_GONE_TEXTS` in `lobstah-telegram`, module `failure`).
const GONE: &str = r#"{"ok":false,"error_code":400,"description":"Bad Request: TOPIC_ID_INVALID"}"#;
const FAIL: &str = r#"{"ok":false,"error_code":500,"description":"fake failure"}"#;
const LIMIT: Duration = Duration::from_secs(25);
const FIRST: i64 = 501;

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
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin)
        .with_telegram_api_base(&fake.base())
        .with_telegram_backoff_ms(100)
        .with_env("LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS", "2000");
    let config = "telegram:\n  enabled: true\n  poll: true\n  permission_cards: true\n  user_id: 11\n  chat_id: 22\n";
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

/// Starts a task and waits for its `nth` topic.
fn started(sb: &Sandbox, fake: &FakeBot, name: &str, nth: usize) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || Some(field(sb, &id, "claude_session_id")).filter(|s| !s.is_empty()));
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let t = Task { id, runtime_id: at["runtime_id"].as_str().unwrap().to_owned(), sid };
    poll("the fake claude", || {
        let log = std::fs::read_to_string(sb.root().join("claude-argv.log")).unwrap_or_default();
        (log.matches("---").count() >= nth).then_some(())
    });
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    poll("a topic", || (count(fake, "createForumTopic") >= nth).then_some(()));
    t
}

fn work(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "go"}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

fn stop(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "fin"}));
    poll("WAITING", || (field(sb, &t.id, "turn") == "WAITING").then_some(()));
}

fn count(fake: &FakeBot, method: &str) -> usize {
    fake.calls().iter().filter(|c| c.method == method).count()
}

/// The icon values sent to one thread (`only`) or to every other thread (`!only`), in call order.
fn icons_of(fake: &FakeBot, thread: i64, only: bool) -> Vec<String> {
    let all = fake.calls().into_iter().filter(|c| c.method == "editForumTopic");
    let bodies = all.map(|c| serde_json::from_str::<Value>(&c.body).unwrap());
    let bodies = bodies.filter(|b| (b["message_thread_id"].as_i64() == Some(thread)) == only);
    bodies.filter_map(|b| b["icon_custom_emoji_id"].as_str().map(str::to_owned)).collect()
}

fn pause(secs: u64) {
    for _ in 0..secs.div_ceil(2) {
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[test]
fn i3_a_permission_card_sets_the_needs_you_icon_and_the_next_turn_sets_working_again() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i3", 1);
        work(sb, &t);
        poll("working", || (icons_of(fake, FIRST, true) == ["icon-working"]).then_some(()));
        let input = json!({"command": "ls", "description": "list"});
        let payload = json!({"hook_event_name": "PermissionRequest", "session_id": t.sid, "tool_name": "Bash", "tool_input": input});
        std::thread::scope(|s| {
            let h = s.spawn(|| sb.hook_stdout("p-i3", &t.id, &t.runtime_id, &payload).unwrap());
            poll("PERMISSION", || (field(sb, &t.id, "turn") == "PERMISSION").then_some(()));
            poll("needs you", || (icons_of(fake, FIRST, true) == ["icon-working", "icon-needs"]).then_some(()));
            h.join().unwrap();
        });
        work(sb, &t);
        poll("working again", || {
            (icons_of(fake, FIRST, true) == ["icon-working", "icon-needs", "icon-working"]).then_some(())
        });
    });
}

/// Runs one turn so the first-prompt retitle is spent, then waits for the icon edits to settle.
fn settle(sb: &Sandbox, fake: &FakeBot, t: &Task) -> usize {
    work(sb, t);
    poll("working", || (icons_of(fake, FIRST, true) == ["icon-working"]).then_some(()));
    stop(sb, t);
    poll("the turn icons", || (icons_of(fake, FIRST, true).len() >= 2).then_some(()));
    pause(2);
    icons_of(fake, FIRST, true).len()
}

#[test]
fn i10_a_permanent_refusal_on_one_topic_neither_repeats_nor_blocks_another_topic() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let one = started(sb, fake, "i10a", 1);
        let base = settle(sb, fake, &one);
        fake.push_front(Reply::new("editForumTopic", 400, GONE).thread(FIRST));
        work(sb, &one);
        poll("the refused edit", || (icons_of(fake, FIRST, true).len() == base + 1).then_some(()));
        let two = started(sb, fake, "i10b", 2);
        work(sb, &two);
        poll("the second icon", || (icons_of(fake, FIRST, false) == ["icon-working"]).then_some(()));
        pause(10);
        assert_eq!(icons_of(fake, FIRST, true).len(), base + 1, "the refused edit was repeated");
        // The sweep is alive: a state change on the refused topic makes a new call.
        stop(sb, &one);
        poll("the next state", || (icons_of(fake, FIRST, true).len() == base + 2).then_some(()));
    });
}

#[test]
fn i11_a_transient_failure_on_one_topic_does_not_starve_another_topic() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let one = started(sb, fake, "i11a", 1);
        let base = settle(sb, fake, &one);
        fake.push_front(Reply::new("editForumTopic", 500, FAIL).thread(FIRST));
        work(sb, &one);
        poll("the failed edit", || (icons_of(fake, FIRST, true).len() > base).then_some(()));
        let two = started(sb, fake, "i11b", 2);
        work(sb, &two);
        poll("the second icon", || (icons_of(fake, FIRST, false) == ["icon-working"]).then_some(()));
    });
}
