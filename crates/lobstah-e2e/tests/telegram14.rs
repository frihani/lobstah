//! Stage 39: photos (`task.send_photo`, `lobstah send-photo`), against a fake Bot API on loopback.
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
const GONE: &str = r#"{"ok":false,"error_code":400,"description":"Bad Request: message thread not found"}"#;
const LIMIT: Duration = Duration::from_secs(20);
const WORD: &str = "zebrafinch7q";
const SECRET_BODY: &str = "abcdef0123456789abcdef";
const OUTSIDE: &str = "lobstah send-photo only works inside a Lobstah-managed terminal, where LOBSTAH_TASK_ID identifies the task to send to";
const USAGE: &str = "usage: lobstah send-photo <path> [caption]";
const NO_TOPIC: &str = "task has no telegram topic yet: ";
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 13, 10, 0x1a, 10, 0, 0xff, 0xfe, 7, 8, 9];

fn topic(thread: i64) -> Reply {
    Reply::new("createForumTopic", 200, &format!(r#"{{"ok":true,"result":{{"message_thread_id":{thread}}}}}"#)).times(1)
}

fn script(first: Vec<Reply>) -> Vec<Reply> {
    let mut all = first; // no-mut: the fixed replies follow
    all.push(Reply::new("editForumTopic", 200, TRUE));
    all.push(Reply::new("getMe", 200, ME));
    all.push(Reply::new("getUpdates", 200, EMPTY).held(300));
    all
}

/// `config` is the whole config file, or `None` for no file.
fn rig(script: Vec<Reply>, config: Option<&str>, body: impl FnOnce(&Sandbox, &FakeBot)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    if let Some(text) = config {
        std::fs::write(sb.root().join("c").join("config.yaml"), text).unwrap();
    }
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    body(&sb, &fake);
}

const ON: &str = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";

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

fn count(fake: &FakeBot, method: &str) -> usize {
    fake.calls().iter().filter(|c| c.method == method).count()
}

fn new_task(sb: &Sandbox) -> String {
    let cwd = sb.root().join("w").join("t");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    r["task_id"].as_str().unwrap().to_owned()
}

fn send(sb: &Sandbox, id: &str, path: &str) -> Result<Value, lobstah_e2e::RpcError> {
    sb.rpc("task.send_photo", &json!({"selector": id, "path": path}))
}

/// Waits until the task has a topic row. A path that does not exist is the probe: it makes no network call.
fn wait_topic(sb: &Sandbox, id: &str) {
    poll("the topic row", || send(sb, id, "/no/such/file").err().filter(|e| !e.message.starts_with(NO_TOPIC)));
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn secret() -> String {
    format!("{}{SECRET_BODY}", concat!("Bear", "er "))
}

fn write_png(sb: &Sandbox, name: &str) -> String {
    let p = sb.root().join("w").join(name);
    std::fs::write(&p, PNG).unwrap();
    p.to_string_lossy().into_owned()
}

fn daemon_logs(sb: &Sandbox) -> Vec<String> {
    let files = std::fs::read_dir(sb.root()).unwrap().flatten();
    let named = files.filter(|e| e.file_name().to_string_lossy().starts_with("daemon"));
    named.map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect()
}

#[test]
fn p1_the_command_sends_one_photo_with_a_redacted_caption() {
    rig(script(vec![topic(501)]), Some(ON), |sb, fake| {
        let _d = common::started(sb);
        let id = new_task(sb);
        wait_topic(sb, &id);
        write_png(sb, "shot.png");
        let caption = format!("{WORD} {}", secret());
        let o = sb.cli_send_photo(&["send-photo", "shot.png", WORD, &secret()], Some(&id)).unwrap();
        assert_eq!((o.status, o.stdout.as_str()), (Some(0), "Sent shot.png to Telegram\n"), "{}", o.stderr);
        let calls: Vec<_> = fake.calls().into_iter().filter(|c| c.method == "sendPhoto").collect();
        assert_eq!(calls.len(), 1);
        let raw = &calls[0].raw;
        assert!(has(raw, b"name=\"chat_id\"\r\n\r\n22\r\n"));
        assert!(has(raw, b"name=\"message_thread_id\"\r\n\r\n501\r\n"));
        assert!(has(raw, b"filename=\"shot.png\""));
        assert!(has(raw, PNG));
        assert!(has(raw, format!("{WORD} Bearer [redacted]").as_bytes()), "{caption}");
        assert!(!has(raw, SECRET_BODY.as_bytes()));
        assert_eq!(count(fake, "deleteForumTopic"), 0);
    });
}

#[test]
fn p8_the_photo_goes_to_the_chat_of_the_topic_row_not_the_config_chat() {
    rig(script(vec![topic(501)]), Some(ON), |sb, fake| {
        let id = {
            let _d = common::started(sb);
            let id = new_task(sb);
            wait_topic(sb, &id);
            id
        };
        let other = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 77\n";
        std::fs::write(sb.root().join("c").join("config.yaml"), other).unwrap();
        let _d = common::started(sb);
        write_png(sb, "row.png");
        let o = sb.cli_send_photo(&["send-photo", "row.png"], Some(&id)).unwrap();
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        let calls: Vec<_> = fake.calls().into_iter().filter(|c| c.method == "sendPhoto").collect();
        assert_eq!(calls.len(), 1);
        assert!(has(&calls[0].raw, b"name=\"chat_id\"\r\n\r\n22\r\n"), "the row chat id is 22");
        assert!(!has(&calls[0].raw, b"name=\"chat_id\"\r\n\r\n77\r\n"));
    });
}

#[test]
fn p2_outside_a_terminal_and_without_arguments_the_command_fails_with_no_call() {
    rig(script(vec![topic(501)]), Some(ON), |sb, fake| {
        let _d = common::started(sb);
        let id = new_task(sb);
        let o = sb.cli_send_photo(&["send-photo", "a.png"], None).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(o.stderr.contains(OUTSIDE), "{}", o.stderr);
        let o = sb.cli_send_photo(&["send-photo"], Some(&id)).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(o.stderr.contains(USAGE), "{}", o.stderr);
        assert_eq!(count(fake, "sendPhoto"), 0);
    });
}

#[test]
fn p3_a_big_file_a_missing_file_and_a_directory_are_refused_with_no_call() {
    rig(script(vec![topic(501)]), Some(ON), |sb, fake| {
        let _d = common::started(sb);
        let id = new_task(sb);
        wait_topic(sb, &id);
        let big = sb.root().join("w").join("big.png");
        std::fs::File::create(&big).unwrap().set_len(10_485_761).unwrap();
        let o = sb.cli_send_photo(&["send-photo", "big.png"], Some(&id)).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(o.stderr.contains("is 10485761 bytes, over the 10485760 byte photo limit"), "{}", o.stderr);
        let o = sb.cli_send_photo(&["send-photo", "missing.png"], Some(&id)).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(o.stderr.contains("cannot be read"), "{}", o.stderr);
        let o = sb.cli_send_photo(&["send-photo", "t"], Some(&id)).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(o.stderr.contains("is a directory"), "{}", o.stderr);
        let edge = sb.root().join("w").join("edge.png");
        std::fs::File::create(&edge).unwrap().set_len(10_485_760).unwrap();
        let o = sb.cli_send_photo(&["send-photo", "edge.png"], Some(&id)).unwrap();
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        assert_eq!(count(fake, "sendPhoto"), 1, "only the file at the limit is sent");
    });
}

#[test]
fn p4_a_task_with_no_topic_is_refused_and_no_topic_is_made_for_it() {
    // The one topic call is held, so the task has no topic while the photo is refused.
    let held = Reply::new("createForumTopic", 200, FAIL).held(6000);
    rig(script(vec![held]), Some(ON), |sb, fake| {
        let _d = common::started(sb);
        let id = new_task(sb);
        poll("the held topic call", || (count(fake, "createForumTopic") == 1).then_some(()));
        let path = write_png(sb, "a.png");
        let e = send(sb, &id, &path).unwrap_err();
        assert_eq!(e.code, "INVALID_REQUEST");
        assert!(e.message.starts_with(NO_TOPIC), "{}", e.message);
        assert_eq!((count(fake, "sendPhoto"), count(fake, "createForumTopic")), (0, 1));
    });
}

#[test]
fn p5_a_deleted_topic_is_not_recreated_and_the_photo_is_not_sent_again() {
    let gone = Reply::new("sendPhoto", 400, GONE).times(1);
    rig(script(vec![topic(501), gone]), Some(ON), |sb, fake| {
        let _d = common::started(sb);
        let id = new_task(sb);
        wait_topic(sb, &id);
        let path = write_png(sb, "a.png");
        let topics = count(fake, "createForumTopic");
        let e = send(sb, &id, &path).unwrap_err();
        assert_eq!(e.code, "INTERNAL");
        assert_eq!(e.message, "Telegram error 400: Bad Request: message thread not found");
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(count(fake, "sendPhoto"), 1);
        assert_eq!(count(fake, "createForumTopic"), topics);
        assert_eq!(count(fake, "deleteForumTopic"), 0);
    });
}

#[test]
fn p6_polling_off_or_no_telegram_gives_the_not_connected_error_and_no_call() {
    let off = "telegram:\n  enabled: true\n  poll: false\n  user_id: 11\n  chat_id: 22\n";
    for config in [Some(off), None] {
        rig(script(vec![]), config, |sb, fake| {
            let _d = common::started(sb);
            let id = new_task(sb);
            let path = write_png(sb, "a.png");
            let e = send(sb, &id, &path).unwrap_err();
            assert_eq!((e.code.as_str(), e.message.as_str()), ("INVALID_REQUEST", "telegram is not connected"));
            let o = sb.cli_send_photo(&["send-photo", &path], Some(&id)).unwrap();
            assert_eq!(o.status, Some(1));
            assert!(o.stderr.contains("telegram is not connected"), "{}", o.stderr);
            assert!(fake.calls().is_empty());
        });
    }
}

#[test]
fn p7_nothing_private_reaches_the_log_and_no_topic_is_deleted() {
    // One failed poll makes the daemon write a log line, so the scan has text to check.
    let first =
        vec![Reply::new("getUpdates", 500, FAIL).times(1), topic(501), Reply::new("sendPhoto", 400, GONE).times(1)];
    rig(script(first), Some(ON), |sb, fake| {
        let _d = common::started(sb);
        let id = new_task(sb);
        wait_topic(sb, &id);
        let path = write_png(sb, "leakname.png");
        let caption = format!("{WORD} {}", secret());
        let r = sb.rpc("task.send_photo", &json!({"selector": id, "path": path, "caption": caption}));
        assert!(r.is_err());
        let o = sb.cli_send_photo(&["send-photo", "leakname.png", WORD, &secret()], Some(&id)).unwrap();
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        let logs = poll("a daemon log", || Some(daemon_logs(sb)).filter(|t| t.iter().any(|x| !x.is_empty())));
        for needle in [WORD, SECRET_BODY, "leakname", path.as_str(), TOKEN] {
            assert!(logs.iter().all(|t| !t.contains(needle)), "the log holds {needle}");
        }
        assert_eq!(count(fake, "deleteForumTopic"), 0);
    });
}
