//! Stage 28: the Telegram long poll, the stored offset and the allowlist, against a fake Bot API on loopback.
//! The token and the message texts are made-up values. Every case points the daemon at the fake, so nothing leaves the machine.
//! The updates are service messages, which the handler drops after the id-only `accepted` line (T4a).
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Call, FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const TEXT: &str = "SECRETMESSAGETEXT";
const POLLING: &str = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;

fn rig(fake: &FakeBot, config: &str, backoff_ms: u64) -> Option<Sandbox> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return None;
    }
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(backoff_ms);
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    Some(sb)
}

fn msg(id: i64, user: i64, chat: i64) -> Value {
    // A service message: the handler drops it quietly, so these stub-era cases still see only the id-only log lines.
    json!({"update_id": id, "message": {"message_id": 1, "forum_topic_edited": {"name": TEXT}, "from": {"id": user, "is_bot": false}, "chat": {"id": chat}}})
}

fn batch(updates: &[Value]) -> String {
    json!({"ok": true, "result": updates}).to_string()
}

/// A script: the given replies, then an empty long poll that never ends the script.
// no-mut: the closing reply is pushed
fn script(mut replies: Vec<Reply>) -> Vec<Reply> {
    replies.push(Reply::new("getUpdates", 200, EMPTY).held(300));
    replies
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

// no-mut: the check may change state
fn wait_for(what: &str, limit: Duration, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while start.elapsed() < limit {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(f(), "timed out waiting for {what}");
}

fn offsets(calls: &[Call]) -> Vec<i64> {
    calls
        .iter()
        .filter(|c| c.method == "getUpdates")
        .map(|c| serde_json::from_str::<Value>(&c.body).unwrap()["offset"].as_i64().unwrap())
        .collect()
}

fn files_with(dir: &Path, needle: &str, skip: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new(); // no-mut: filled while walking
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
        if kind.is_dir() {
            found.extend(files_with(&path, needle, skip));
        } else if kind.is_file() && path != skip {
            let bytes = std::fs::read(&path).unwrap_or_default();
            if String::from_utf8_lossy(&bytes).contains(needle) {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn t01_accepted_updates_reach_the_stub_in_order() {
    let fake = FakeBot::start(script(vec![
        Reply::new("getUpdates", 200, &batch(&[msg(101, 11, 22), msg(102, 11, 22)])).times(1),
    ]))
    .unwrap();
    let Some(sb) = rig(&fake, POLLING, 100) else { return };
    let _d = common::started(&sb);
    wait_for("update 102", Duration::from_secs(10), || log(&sb).contains("telegram: update 102 accepted"));
    let l = log(&sb);
    assert!(l.find("update 101 accepted").unwrap() < l.find("update 102 accepted").unwrap(), "{l}");
    let calls = fake.calls();
    assert!(calls.iter().all(|c| c.method == "getUpdates" || c.method == "setMyCommands"), "{calls:?}");
    wait_for("the next poll", Duration::from_secs(5), || offsets(&fake.calls()).contains(&103));
    assert_eq!(offsets(&fake.calls())[0], 0);
}

#[test]
fn t02_other_senders_and_kinds_are_dropped_with_id_only_lines_and_no_reply() {
    let edited = json!({"update_id": 204, "edited_message": {"text": TEXT, "from": {"id": 11}, "chat": {"id": 22}}});
    let callback = json!({"update_id": 203, "callback_query": {"id": "x", "data": TEXT, "from": {"id": 99}, "message": {"chat": {"id": 22}}}});
    let updates = [msg(201, 99, 22), msg(202, 11, 99), callback, edited, msg(205, 11, 22)];
    let fake = FakeBot::start(script(vec![Reply::new("getUpdates", 200, &batch(&updates)).times(1)])).unwrap();
    let Some(sb) = rig(&fake, POLLING, 100) else { return };
    let _d = common::started(&sb);
    wait_for("update 205", Duration::from_secs(10), || log(&sb).contains("telegram: update 205 accepted"));
    let l = log(&sb);
    for want in [
        "telegram: update 201 dropped: sender not allowed, sender 99",
        "telegram: update 202 dropped: chat not allowed, sender 11",
        "telegram: update 203 dropped: sender not allowed, sender 99",
        "telegram: update 204 dropped: kind not handled, sender 11",
    ] {
        assert!(l.contains(want), "{want}\n{l}");
    }
    for id in 201..=204 {
        assert!(!l.contains(&format!("update {id} accepted")), "{l}");
    }
    assert!(
        fake.calls().iter().all(|c| c.method == "getUpdates" || c.method == "setMyCommands"),
        "a method other than getUpdates was called"
    );
    let token_file = sb.root().join("c").join("token");
    assert!(!l.contains(TEXT) && !l.contains(TOKEN), "{l}");
    assert_eq!(files_with(sb.root(), TOKEN, &token_file), Vec::<PathBuf>::new());
    assert_eq!(files_with(sb.root(), TEXT, &token_file), Vec::<PathBuf>::new());
}

#[test]
fn t03_a_restart_sends_the_stored_offset_and_handles_nothing_twice() {
    let fake = FakeBot::start(script(vec![
        Reply::new("getUpdates", 200, &batch(&[msg(301, 11, 22), msg(302, 11, 22)])).times(1),
    ]))
    .unwrap();
    let Some(sb) = rig(&fake, POLLING, 100) else { return };
    let d = common::started(&sb);
    wait_for("update 302", Duration::from_secs(10), || log(&sb).contains("telegram: update 302 accepted"));
    wait_for("the next poll", Duration::from_secs(5), || offsets(&fake.calls()).contains(&303));
    d.stop().unwrap();
    let before = fake.calls().len();
    let _again = common::started(&sb);
    // The menu call can come first, so wait for a poll, not for any call.
    wait_for("a poll after the restart", Duration::from_secs(10), || !offsets(&fake.calls()[before..]).is_empty());
    let after = offsets(&fake.calls()[before..]);
    assert_eq!(after[0], 303, "{after:?}");
    let l = log(&sb);
    assert_eq!(l.matches("update 301 accepted").count(), 1, "{l}");
    assert_eq!(l.matches("update 302 accepted").count(), 1, "{l}");
}

#[test]
fn t04_three_server_errors_then_recovery_and_the_daemon_still_answers() {
    let err = r#"{"ok":false,"error_code":500,"description":"boom"}"#;
    let fake = FakeBot::start(script(vec![
        Reply::new("getUpdates", 500, err).times(3),
        Reply::new("getUpdates", 200, &batch(&[msg(401, 11, 22)])).times(1),
    ]))
    .unwrap();
    let Some(sb) = rig(&fake, POLLING, 300) else { return };
    let d = common::started(&sb);
    wait_for("the first failure", Duration::from_secs(10), || log(&sb).contains("getUpdates failed"));
    // The outage lasts 300 + 600 ms of backoff, so these calls run inside it.
    let list = sb.cli(&["list", "--json"]).unwrap();
    assert_eq!(list.status, Some(0), "{}", list.stderr);
    assert!(sb.hook("00000000-0000-4000-8000-000000000001", "r1", &json!({"hook_event_name": "Stop"})).is_ok());
    assert!(d.ping().is_ok());
    wait_for("update 401", Duration::from_secs(15), || log(&sb).contains("telegram: update 401 accepted"));
    assert!(fake.calls().iter().filter(|c| c.method == "getUpdates").count() >= 4);
    let l = log(&sb);
    assert!(!l.contains(TOKEN) && !l.contains("127.0.0.1"), "{l}");
}

#[test]
fn t05_a_429_delays_the_next_call_by_retry_after() {
    let limited = r#"{"ok":false,"error_code":429,"description":"slow down","parameters":{"retry_after":1}}"#;
    let fake = FakeBot::start(script(vec![Reply::new("getUpdates", 429, limited).times(1)])).unwrap();
    let Some(sb) = rig(&fake, POLLING, 50) else { return };
    let _d = common::started(&sb);
    let polls = || fake.calls().into_iter().filter(|c| c.method == "getUpdates").collect::<Vec<_>>();
    wait_for("two calls", Duration::from_secs(10), || polls().len() >= 2);
    let calls = polls();
    assert!(
        calls[1].at.duration_since(calls[0].at) >= Duration::from_secs(1),
        "{:?}",
        calls[1].at.duration_since(calls[0].at)
    );
}

#[test]
fn t06_sigterm_stops_the_daemon_within_three_seconds_during_an_open_long_poll() {
    let fake = FakeBot::start(vec![Reply::new("getUpdates", 200, EMPTY).held(20_000)]).unwrap();
    let Some(sb) = rig(&fake, POLLING, 100) else { return };
    let d = common::started(&sb);
    wait_for("the open poll", Duration::from_secs(10), || !fake.calls().is_empty());
    let start = Instant::now();
    let code = d.stop().unwrap();
    assert!(start.elapsed() < Duration::from_secs(3), "{:?}", start.elapsed());
    assert_eq!(code, Some(0));
}

#[test]
fn t07_disabled_or_without_the_poll_switch_makes_no_call() {
    for (config, line) in [
        ("telegram:\n  enabled: false\n  poll: true\n  user_id: 11\n  chat_id: 22\n", None),
        ("telegram:\n  enabled: true\n  user_id: 11\n  chat_id: 22\n", Some("telegram polling is off")),
        ("telegram:\n  enabled: true\n  poll: false\n  user_id: 11\n  chat_id: 22\n", Some("telegram polling is off")),
    ] {
        let fake = FakeBot::start(script(vec![])).unwrap();
        let Some(sb) = rig(&fake, config, 100) else { return };
        let _d = common::started(&sb);
        std::thread::sleep(Duration::from_millis(1500));
        assert!(fake.calls().is_empty(), "{config}: {:?}", fake.calls());
        let l = log(&sb);
        if let Some(line) = line {
            assert!(l.contains(line), "{l}");
        }
        assert!(!l.contains("not built"), "{l}");
    }
}
