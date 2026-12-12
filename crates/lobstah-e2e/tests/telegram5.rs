//! Stage 31: reply mirroring and the error alert (slice T5a), against a fake Bot API on loopback.
//! The token and every text are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Call, FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const POLLING: &str = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";
const NO_POLL: &str = "telegram:\n  enabled: true\n  poll: false\n  user_id: 11\n  chat_id: 22\n";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const LIMIT: Duration = Duration::from_secs(20);
const ALERT: &str = "Claude stopped with an error. Open the task to check it.";

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

fn rig(fake: &FakeBot, config: &str) -> Option<Sandbox> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return None;
    }
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    Some(sb)
}

fn bot() -> FakeBot {
    let topic = r#"{"ok":true,"result":{"message_thread_id":501}}"#;
    let script =
        vec![Reply::new("createForumTopic", 200, topic).times(1), Reply::new("getUpdates", 200, EMPTY).held(300)];
    FakeBot::start(script).unwrap()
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

/// A desktop task with a live fake claude and a waiting turn.
fn started(sb: &Sandbox) -> Task {
    let cwd = sb.root().join("w").join("t5");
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

fn prompt(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "go"}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

fn stop(sb: &Sandbox, t: &Task, reply: &str) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": reply}));
}

fn sends(fake: &FakeBot) -> Vec<Call> {
    fake.calls().into_iter().filter(|c| c.method == "sendMessage").collect()
}

fn body(c: &Call) -> Value {
    serde_json::from_str(&c.body).unwrap()
}

fn texts(fake: &FakeBot) -> Vec<String> {
    sends(fake).iter().map(|c| body(c)["text"].as_str().unwrap().to_owned()).collect()
}

fn count(fake: &FakeBot, text: &str) -> usize {
    texts(fake).iter().filter(|t| t.as_str() == text).count()
}

fn wait_text(fake: &FakeBot, text: &str) {
    poll(text, || (count(fake, text) > 0).then_some(()));
}

fn log(sb: &Sandbox) -> String {
    // no-mut: the list is sorted in place
    let mut files: Vec<PathBuf> = std::fs::read_dir(sb.root())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "err") && p.file_name().unwrap().to_string_lossy().starts_with("daemon")
        })
        .collect();
    files.sort();
    files.iter().map(|f| std::fs::read_to_string(f).unwrap_or_default()).collect()
}

/// Files under `dir` that hold `needle`, skipping the SQLite files: they keep the reply as received (decision 27).
fn leaks(dir: &Path, needle: &str) -> Vec<PathBuf> {
    // no-mut: filled in the loop
    let mut found = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let kind = std::fs::symlink_metadata(&p).unwrap().file_type();
        if kind.is_dir() {
            found.extend(leaks(&p, needle));
        } else if kind.is_file()
            && !p.to_string_lossy().contains(".db")
            && std::fs::read(&p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            found.push(p);
        }
    }
    found
}

macro_rules! with_rig {
    ($fake:ident, $sb:ident, $t:ident, $body:block) => {{
        let $fake = bot();
        let Some($sb) = rig(&$fake, POLLING) else { return };
        let _d = common::started(&$sb);
        let $t = started(&$sb);
        poll("the topic", || (!$fake.calls().iter().all(|c| c.method != "createForumTopic")).then_some(()));
        $body
    }};
}

#[test]
fn c01_a_completed_reply_appears_once_in_the_topic_and_is_silent() {
    with_rig!(fake, sb, t, {
        prompt(&sb, &t);
        stop(&sb, &t, "all done here");
        wait_text(&fake, "all done here");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(count(&fake, "all done here"), 1);
        let sent = sends(&fake);
        let b = body(sent.iter().find(|c| body(c)["text"] == "all done here").unwrap());
        assert_eq!(b["disable_notification"], true);
        assert_eq!(b["message_thread_id"], 501);
    });
}

#[test]
fn c02_the_same_stop_twice_and_after_a_restart_sends_once() {
    let fake = bot();
    let Some(sb) = rig(&fake, POLLING) else { return };
    let t = {
        let _d = common::started(&sb);
        let t = started(&sb);
        prompt(&sb, &t);
        stop(&sb, &t, "once only");
        stop(&sb, &t, "once only");
        wait_text(&fake, "once only");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(count(&fake, "once only"), 1);
        t
    };
    let _again = common::started(&sb);
    stop(&sb, &t, "once only");
    stop(&sb, &t, "after restart");
    wait_text(&fake, "after restart");
    assert_eq!(count(&fake, "once only"), 1);
}

#[test]
fn c03_a_reply_with_a_fake_aws_key_arrives_redacted() {
    let raw = format!("AKIA{}", "ABCDEFGH12345678");
    with_rig!(fake, sb, t, {
        prompt(&sb, &t);
        stop(&sb, &t, &format!("key {raw} end"));
        wait_text(&fake, "key [redacted] end");
        assert!(fake.calls().iter().all(|c| !c.body.contains(&raw) && !c.path.contains(&raw)));
        assert!(!log(&sb).contains(&raw));
        assert!(leaks(sb.root(), &raw).is_empty(), "{:?}", leaks(sb.root(), &raw));
    });
}

#[test]
fn c04_a_long_reply_arrives_as_ordered_chunks() {
    with_rig!(fake, sb, t, {
        prompt(&sb, &t);
        stop(&sb, &t, &format!("{}{}{}", "A".repeat(4096), "B".repeat(4096), "C".repeat(808)));
        poll("three chunks", || (sends(&fake).len() == 3).then_some(()));
        let got = texts(&fake);
        let lens: Vec<usize> = got.iter().map(|t| t.encode_utf16().count()).collect();
        assert_eq!(lens, [4096, 4096, 808]);
        assert!(got[0].starts_with('A') && got[1].starts_with('B') && got[2].starts_with('C'));
    });
}

#[test]
fn c05_tool_hooks_compaction_and_an_empty_stop_send_nothing() {
    with_rig!(fake, sb, t, {
        prompt(&sb, &t);
        for name in ["PreToolUse", "PostToolUse", "PreCompact", "PostCompact"] {
            hook(
                &sb,
                &t,
                &json!({"hook_event_name": name, "session_id": t.sid, "last_assistant_message": "NOT-MIRRORED"}),
            );
        }
        stop(&sb, &t, "");
        stop(&sb, &t, "marker after the hooks");
        wait_text(&fake, "marker after the hooks");
        assert_eq!(texts(&fake), ["marker after the hooks"]);
    });
}

#[test]
fn c06_an_error_turn_sends_one_alert_that_is_not_silent() {
    with_rig!(fake, sb, t, {
        prompt(&sb, &t);
        hook(&sb, &t, &json!({"hook_event_name": "StopFailure", "session_id": t.sid}));
        hook(&sb, &t, &json!({"hook_event_name": "StopFailure", "session_id": t.sid}));
        wait_text(&fake, ALERT);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(texts(&fake), [ALERT]);
        assert_eq!(body(&sends(&fake)[0])["disable_notification"], false);
        assert_eq!(field(&sb, &t.id, "turn"), "ERROR");
    });
}

#[test]
fn c07_with_poll_off_nothing_is_sent() {
    let fake = bot();
    let Some(sb) = rig(&fake, NO_POLL) else { return };
    let _d = common::started(&sb);
    let t = started(&sb);
    prompt(&sb, &t);
    stop(&sb, &t, "```sh\n! echo quiet\n```");
    // The stored reply is visible as an offered command: the Stop ran and sent nothing.
    poll("the stored reply", || {
        let r = sb.rpc("task.commands", &json!({"selector": t.id})).ok()?;
        r.to_string().contains("echo quiet").then_some(())
    });
    prompt(&sb, &t);
    hook(&sb, &t, &json!({"hook_event_name": "StopFailure", "session_id": t.sid}));
    poll("ERROR", || (field(&sb, &t.id, "turn") == "ERROR").then_some(()));
    std::thread::sleep(Duration::from_millis(500));
    assert!(fake.calls().is_empty(), "{:?}", fake.calls().iter().map(|c| c.method.clone()).collect::<Vec<_>>());
}
