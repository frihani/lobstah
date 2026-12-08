//! Stage 43: the topic icon of a task, against a fake Bot API on loopback.
//! The token, the ids and every text are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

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
const FAIL: &str = r#"{"ok":false,"error_code":500,"description":"fake failure"}"#;
const ONLY_DONE: &str = r#"{"ok":true,"result":[{"emoji":"💼","custom_emoji_id":"icon-done"}]}"#;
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

/// Sleeps `secs` seconds in steps of at most two seconds.
fn pause(secs: u64) {
    for _ in 0..secs.div_ceil(2) {
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[test]
fn i1_a_working_turn_sets_the_working_icon_in_its_topic() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i1");
        work(sb, &t);
        wait_icons(fake, &["icon-working"]);
        let b = &icon_bodies(fake)[0];
        assert_eq!((b["chat_id"].as_i64(), b["message_thread_id"].as_i64()), (Some(22), Some(501)));
        assert!(b.get("name").is_none(), "{b}");
    });
}

#[test]
fn i2_the_end_of_the_turn_clears_the_icon_with_an_empty_value() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i2");
        work(sb, &t);
        wait_icons(fake, &["icon-working"]);
        stop(sb, &t);
        wait_icons(fake, &["icon-working", ""]);
    });
}

#[test]
fn i4_an_error_stop_sets_the_error_icon() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i4");
        work(sb, &t);
        wait_icons(fake, &["icon-working"]);
        hook(sb, &t, &json!({"hook_event_name": "StopFailure", "session_id": t.sid}));
        poll("ERROR", || (field(sb, &t.id, "turn") == "ERROR").then_some(()));
        wait_icons(fake, &["icon-working", "icon-error"]);
    });
}

#[test]
fn i5_complete_sets_the_done_icon_and_reopen_after_archive_sets_the_live_icon() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i5");
        work(sb, &t);
        wait_icons(fake, &["icon-working"]);
        stop(sb, &t);
        wait_icons(fake, &["icon-working", ""]);
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        wait_icons(fake, &["icon-working", "", "icon-done"]);
        sb.rpc("task.archive", &json!({"selector": t.id, "force": true})).unwrap();
        poll("the close", || (count(fake, "closeForumTopic") == 1).then_some(()));
        sb.rpc("task.reopen", &json!({"selector": t.id})).unwrap();
        wait_icons(fake, &["icon-working", "", "icon-done", ""]);
        assert_eq!(count(fake, "reopenForumTopic"), 1);
    });
}

#[test]
fn i12_no_icon_edit_follows_the_close_of_a_topic() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i12");
        work(sb, &t);
        wait_icons(fake, &["icon-working"]);
        stop(sb, &t);
        wait_icons(fake, &["icon-working", ""]);
        sb.rpc("task.archive", &json!({"selector": t.id, "force": true})).unwrap();
        poll("the close", || (count(fake, "closeForumTopic") == 1).then_some(()));
        pause(10);
        let calls = fake.calls();
        let close = calls.iter().position(|c| c.method == "closeForumTopic").unwrap();
        let after = calls[close..].iter().filter(|c| c.method == "editForumTopic" && c.body.contains("icon_custom"));
        assert_eq!(after.count(), 0, "an icon edit followed the close");
        assert_eq!(count(fake, "reopenForumTopic"), 0);
    });
}

#[test]
fn i6_repeated_events_with_the_same_state_cause_no_further_icon_call() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i6");
        work(sb, &t);
        wait_icons(fake, &["icon-working"]);
        let all = count(fake, "editForumTopic");
        for _ in 0..3 {
            hook(sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "again"}));
            pause(2);
        }
        pause(4);
        assert_eq!(icons(fake), ["icon-working"]);
        assert_eq!(count(fake, "editForumTopic"), all);
    });
}

#[test]
fn i7_the_sticker_list_is_fetched_once_across_several_icon_changes() {
    rig(script(vec![]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i7");
        work(sb, &t);
        wait_icons(fake, &["icon-working"]);
        stop(sb, &t);
        wait_icons(fake, &["icon-working", ""]);
        work(sb, &t);
        wait_icons(fake, &["icon-working", "", "icon-working"]);
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        wait_icons(fake, &["icon-working", "", "icon-working", "icon-done"]);
        assert_eq!(count(fake, STICKERS), 1);
    });
}

#[test]
fn i8_a_failing_sticker_list_sets_no_icon_and_is_not_fetched_again_in_the_window() {
    rig(script(vec![Reply::new(STICKERS, 500, FAIL)]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i8");
        work(sb, &t);
        poll("one fetch", || (count(fake, STICKERS) >= 1).then_some(()));
        pause(10);
        assert_eq!(count(fake, STICKERS), 1);
        assert_eq!(icons(fake), Vec::<String>::new());
        sb.rpc("task.rename", &json!({"selector": t.id, "title": "other"})).unwrap();
        poll("the title edit", || {
            fake.calls()
                .iter()
                .any(|c| c.method == "editForumTopic" && c.body.contains("\"name\"") && c.body.contains("other"))
                .then_some(())
        });
    });
}

#[test]
fn i9_a_list_without_the_emoji_sends_no_icon_for_that_state_and_nothing_fails() {
    rig(script(vec![Reply::new(STICKERS, 200, ONLY_DONE)]), |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, fake, "i9");
        work(sb, &t);
        poll("one fetch", || (count(fake, STICKERS) >= 1).then_some(()));
        pause(8);
        assert_eq!(icons(fake), Vec::<String>::new());
        sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
        wait_icons(fake, &["icon-done"]);
        assert_eq!(count(fake, STICKERS), 1);
    });
}
