//! Stage 29: Telegram topics and the outbox (slice T3), against a fake Bot API on loopback.
//! The token and every text are made-up. The daemon points at the fake, so nothing leaves the machine.
//! The secret text reaches the daemon only through the test RPC `telegram.queue` (a loopback base only) or a task title.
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
const SECRET: &str = "Bearer abcdef0123456789abcdef";
const RAW: &str = "abcdef0123456789abcdef";
const POLLING: &str = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";
const NO_POLL: &str = "telegram:\n  enabled: true\n  poll: false\n  user_id: 11\n  chat_id: 22\n";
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

fn poll_idle() -> Reply {
    Reply::new("getUpdates", 200, EMPTY).held(300)
}

fn wait_for(what: &str, limit: Duration, f: impl Fn() -> bool) {
    let start = Instant::now();
    while start.elapsed() < limit {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(f(), "timed out waiting for {what}");
}

fn of(fake: &FakeBot, method: &str) -> Vec<Call> {
    fake.calls().into_iter().filter(|c| c.method == method).collect()
}

fn body(c: &Call) -> Value {
    serde_json::from_str(&c.body).unwrap()
}

fn texts(fake: &FakeBot) -> Vec<String> {
    of(fake, "sendMessage").iter().map(|c| body(c)["text"].as_str().unwrap().to_owned()).collect()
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

/// Files under `dir` that hold `needle`, skipping the SQLite files: they hold a title or a turn as received (decision 27).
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

fn new_task(sb: &Sandbox, name: &str) -> String {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    r["task_id"].as_str().unwrap().to_owned()
}

fn queue(sb: &Sandbox, id: &str, text: &str, alert: bool) {
    sb.rpc("telegram.queue", &json!({"selector": id, "text": text, "alert": alert})).unwrap();
}

macro_rules! with_rig {
    ($fake:ident, $sb:ident, $config:expr, $ms:expr, $script:expr, $body:block) => {{
        let $fake = FakeBot::start($script).unwrap();
        let Some($sb) = rig(&$fake, $config, $ms) else { return };
        let _argv = $sb.install_fake_claude().unwrap();
        let _d = common::started(&$sb);
        $body
    }};
}

#[test]
fn a_secret_is_redacted_in_the_body_the_log_and_every_file_and_messages_are_silent() {
    with_rig!(fake, sb, POLLING, 50, vec![poll_idle()], {
        let id = new_task(&sb, "plain");
        wait_for("the topic", Duration::from_secs(10), || of(&fake, "createForumTopic").len() == 1);
        queue(&sb, &id, &format!("token {SECRET} end"), false);
        queue(&sb, &id, "alert text", true);
        wait_for("both sends", Duration::from_secs(10), || of(&fake, "sendMessage").len() == 2);
        let sent = of(&fake, "sendMessage");
        assert_eq!(body(&sent[0])["text"], "token Bearer [redacted] end");
        assert_eq!(body(&sent[0])["disable_notification"], true);
        assert_eq!(body(&sent[1])["disable_notification"], false);
        assert!(body(&sent[0]).get("parse_mode").is_none());
        assert!(fake.calls().iter().all(|c| !c.body.contains(RAW) && !c.path.contains(RAW)));
        assert!(!log(&sb).contains(RAW));
        assert!(leaks(sb.root(), RAW).is_empty(), "{:?}", leaks(sb.root(), RAW));
    });
}

#[test]
fn nine_thousand_characters_arrive_as_three_ordered_messages() {
    with_rig!(fake, sb, POLLING, 50, vec![poll_idle()], {
        let id = new_task(&sb, "long");
        queue(&sb, &id, &"x".repeat(9000), false);
        wait_for("three sends", Duration::from_secs(10), || of(&fake, "sendMessage").len() == 3);
        let lens: Vec<usize> = texts(&fake).iter().map(|t| t.encode_utf16().count()).collect();
        assert_eq!(lens, [4096, 4096, 808]);
    });
}

#[test]
fn a_gone_topic_gives_one_new_topic_for_two_waiting_rows() {
    let gone = r#"{"ok":false,"error_code":400,"description":"Bad Request: message thread not found"}"#;
    let script = vec![Reply::new("sendMessage", 400, gone).times(1), poll_idle()];
    with_rig!(fake, sb, POLLING, 50, script, {
        let id = new_task(&sb, "gone");
        wait_for("the topic", Duration::from_secs(10), || of(&fake, "createForumTopic").len() == 1);
        queue(&sb, &id, "one", false);
        queue(&sb, &id, "two", false);
        wait_for("three send calls", Duration::from_secs(10), || of(&fake, "sendMessage").len() == 3);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(of(&fake, "createForumTopic").len(), 2);
        let threads: Vec<i64> =
            of(&fake, "sendMessage").iter().map(|c| body(c)["message_thread_id"].as_i64().unwrap()).collect();
        assert_eq!(threads[1], threads[2]);
        assert_ne!(threads[0], threads[1]);
    });
}

#[test]
fn a_429_and_a_500_are_retried() {
    let limited = r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":1}}"#;
    let script = vec![
        Reply::new("sendMessage", 429, limited).times(1),
        Reply::new("sendMessage", 500, r#"{"ok":false,"error_code":500,"description":"x"}"#).times(1),
        poll_idle(),
    ];
    with_rig!(fake, sb, POLLING, 50, script, {
        let id = new_task(&sb, "retry");
        queue(&sb, &id, "again", false);
        wait_for("three attempts", Duration::from_secs(15), || of(&fake, "sendMessage").len() == 3);
        assert_eq!(texts(&fake), ["again", "again", "again"]);
        let at: Vec<_> = of(&fake, "sendMessage").iter().map(|c| c.at).collect();
        assert!(at[1] - at[0] >= Duration::from_millis(900));
    });
}

#[test]
fn a_400_drops_the_chunk_and_the_rest_of_its_message() {
    let bad = r#"{"ok":false,"error_code":400,"description":"Bad Request: chat not found"}"#;
    let script = vec![Reply::new("sendMessage", 400, bad).times(1), poll_idle()];
    with_rig!(fake, sb, POLLING, 50, script, {
        let id = new_task(&sb, "drop");
        queue(&sb, &id, &"y".repeat(9000), false);
        queue(&sb, &id, "after", false);
        wait_for("the next message", Duration::from_secs(10), || texts(&fake).contains(&"after".to_owned()));
        assert_eq!(texts(&fake).len(), 2);
    });
}

#[test]
fn rows_in_the_outbox_go_out_after_a_restart() {
    let failing = r#"{"ok":false,"error_code":500,"description":"x"}"#;
    let script = vec![Reply::new("sendMessage", 500, failing).times(3), poll_idle()];
    let fake = FakeBot::start(script).unwrap();
    let Some(sb) = rig(&fake, POLLING, 1000) else { return };
    let _argv = sb.install_fake_claude().unwrap();
    let id = {
        let _d = common::started(&sb);
        let id = new_task(&sb, "restart");
        queue(&sb, &id, "one", false);
        queue(&sb, &id, "two", false);
        wait_for("a failed send", Duration::from_secs(10), || !of(&fake, "sendMessage").is_empty());
        id
    };
    let _again = common::started(&sb);
    wait_for("five send calls", Duration::from_secs(30), || of(&fake, "sendMessage").len() == 5);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(texts(&fake)[3..], ["one", "two"]);
    assert_eq!(of(&fake, "sendMessage").len(), 5, "{id}");
}

#[test]
fn a_full_queue_logs_a_warning_with_ids_only() {
    let failing = r#"{"ok":false,"error_code":500,"description":"x"}"#;
    with_rig!(fake, sb, POLLING, 5000, vec![Reply::new("sendMessage", 500, failing), poll_idle()], {
        let id = new_task(&sb, "cap");
        for n in 0..205 {
            queue(&sb, &id, &format!("secret-text-{n}"), false);
        }
        wait_for("the warning", Duration::from_secs(10), || log(&sb).matches("outbox full").count() >= 5);
        assert!(!log(&sb).contains("secret-text"));
    });
}

#[test]
fn a_slow_send_does_not_delay_list_or_the_rpc() {
    let script =
        vec![Reply::new("sendMessage", 200, r#"{"ok":true,"result":{"message_id":1}}"#).held(5000), poll_idle()];
    with_rig!(fake, sb, POLLING, 50, script, {
        let id = new_task(&sb, "slow");
        queue(&sb, &id, "slow one", false);
        wait_for("the held send", Duration::from_secs(10), || !of(&fake, "sendMessage").is_empty());
        let start = Instant::now();
        sb.rpc("task.list", &json!({"all": true})).unwrap();
        assert_eq!(sb.cli(&["list"]).unwrap().status, Some(0));
        queue(&sb, &id, "second", false);
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    });
}

/// Calls that are not topic or message work: the poll, the menu and the typing indicator.
const QUIET: [&str; 3] = ["getUpdates", "setMyCommands", "sendChatAction"];

#[test]
fn rename_complete_reopen_and_archive_call_the_right_topic_methods() {
    with_rig!(fake, sb, POLLING, 50, vec![poll_idle()], {
        let id = new_task(&sb, "alpha");
        let calls = |n: usize| {
            wait_for("calls", Duration::from_secs(10), || {
                fake.calls().iter().filter(|c| !QUIET.contains(&c.method.as_str())).count() >= n
            })
        };
        calls(1);
        sb.rpc("task.rename", &json!({"selector": id, "title": format!("fix {SECRET}")})).unwrap();
        calls(2);
        sb.rpc("task.complete", &json!({"selector": id, "force": true})).unwrap();
        calls(4);
        sb.rpc("task.reopen", &json!({"selector": id})).unwrap();
        calls(5);
        sb.rpc("task.archive", &json!({"selector": id, "force": true})).unwrap();
        calls(7);
        sb.rpc("task.reopen", &json!({"selector": id})).unwrap();
        calls(9);
        let all: Vec<Call> = fake.calls().into_iter().filter(|c| !QUIET.contains(&c.method.as_str())).collect();
        let methods: Vec<&str> = all.iter().map(|c| c.method.as_str()).collect();
        let want = [
            "createForumTopic",
            "editForumTopic",
            "editForumTopic",
            "sendMessage",
            "editForumTopic",
            "editForumTopic",
            "closeForumTopic",
            "editForumTopic",
            "reopenForumTopic",
        ];
        assert_eq!(methods, want);
        let names: Vec<String> = all.iter().filter_map(|c| body(c)["name"].as_str().map(str::to_owned)).collect();
        assert_eq!(names[0], "alpha");
        assert_eq!(names[1], "fix Bearer [redacted]");
        assert_eq!(names[2], "\u{2713} fix Bearer [redacted]");
        assert_eq!(names[3], "fix Bearer [redacted]");
        assert_eq!(names[4], "\u{2713} fix Bearer [redacted]");
        assert!(all.iter().all(|c| !c.body.contains(RAW)));
        assert!(of(&fake, "deleteForumTopic").is_empty());
    });
}

#[test]
fn a_title_with_a_secret_gives_a_redacted_topic_name() {
    with_rig!(fake, sb, POLLING, 50, vec![poll_idle()], {
        let id = new_task(&sb, "titled");
        wait_for("the topic", Duration::from_secs(10), || of(&fake, "createForumTopic").len() == 1);
        sb.rpc("task.rename", &json!({"selector": id, "title": format!("fix {SECRET}")})).unwrap();
        wait_for("the rename", Duration::from_secs(10), || of(&fake, "editForumTopic").len() == 1);
        let name = body(&of(&fake, "editForumTopic")[0])["name"].as_str().unwrap().to_owned();
        assert!(name.contains("redacted") && !name.contains(RAW), "{name}");
        assert!(fake.calls().iter().all(|c| !c.body.contains(RAW)));
        assert!(!log(&sb).contains(RAW));
    });
}

#[test]
fn without_poll_nothing_is_called_or_queued() {
    with_rig!(fake, sb, NO_POLL, 50, vec![poll_idle()], {
        let id = new_task(&sb, "quiet");
        sb.rpc("task.rename", &json!({"selector": id, "title": "other"})).unwrap();
        sb.rpc("task.complete", &json!({"selector": id, "force": true})).unwrap();
        sb.rpc("task.reopen", &json!({"selector": id})).unwrap();
        assert!(sb.rpc("telegram.queue", &json!({"selector": id, "text": "x"})).is_err());
        std::thread::sleep(Duration::from_secs(1));
        assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    });
}

#[test]
fn reopen_of_an_archived_task_whose_topic_is_gone_makes_one_topic_and_says_so() {
    let ok = r#"{"ok":true,"result":true}"#;
    let gone = r#"{"ok":false,"error_code":400,"description":"Bad Request: TOPIC_ID_INVALID"}"#;
    let script = vec![
        Reply::new("editForumTopic", 200, ok).times(1),
        Reply::new("editForumTopic", 400, gone).times(1),
        poll_idle(),
    ];
    with_rig!(fake, sb, POLLING, 50, script, {
        let id = new_task(&sb, "archived");
        wait_for("the topic", Duration::from_secs(10), || of(&fake, "createForumTopic").len() == 1);
        sb.rpc("task.archive", &json!({"selector": id, "force": true})).unwrap();
        wait_for("the close", Duration::from_secs(10), || of(&fake, "closeForumTopic").len() == 1);
        let old = body(&of(&fake, "closeForumTopic")[0])["message_thread_id"].clone();
        sb.rpc("task.reopen", &json!({"selector": id})).unwrap();
        wait_for("the message", Duration::from_secs(10), || !of(&fake, "sendMessage").is_empty());
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(of(&fake, "createForumTopic").len(), 2);
        assert_eq!(texts(&fake), ["The old topic was gone. This topic replaces it."]);
        assert_ne!(body(&of(&fake, "sendMessage")[0])["message_thread_id"], old);
        assert!(of(&fake, "reopenForumTopic").is_empty() && of(&fake, "deleteForumTopic").is_empty());
    });
}
