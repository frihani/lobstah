//! Stage 29, second file: delete and purge farewells, a task with no topic, and the switch off, against a fake Bot API.
//! Skips like `telegram3.rs`: each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Call, FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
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

fn new_task(sb: &Sandbox, name: &str) -> String {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    r["task_id"].as_str().unwrap().to_owned()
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

/// The rows of the sandbox database, read-only. A table with data shows as `INSERT INTO`.
fn db_dump(sb: &Sandbox) -> String {
    let db = sb.root().join("s").join("state.db");
    sb.assert_inside(&db).unwrap();
    let o = std::process::Command::new("sqlite3").args(["-readonly"]).arg(&db).arg(".dump").output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The topic calls after the creation, in order, with their request bodies.
fn since_create(fake: &FakeBot) -> Vec<Call> {
    fake.calls()
        .into_iter()
        .filter(|c| c.method != "getUpdates" && c.method != "setMyCommands" && c.method != "createForumTopic")
        .collect()
}

fn assert_farewell(fake: &FakeBot, from: usize) {
    wait_for("the farewell", Duration::from_secs(10), || since_create(fake).len() >= from + 3);
    let calls = since_create(fake);
    let methods: Vec<&str> = calls[from..from + 3].iter().map(|c| c.method.as_str()).collect();
    assert_eq!(methods, ["sendMessage", "editForumTopic", "closeForumTopic"]);
    assert_eq!(body(&calls[from])["text"], "This task was deleted.");
    assert!(body(&calls[from + 1])["name"].as_str().unwrap().starts_with("\u{1F5D1} "));
    let thread = body(&calls[from])["message_thread_id"].clone();
    assert!(calls[from..from + 3].iter().all(|c| body(c)["message_thread_id"] == thread));
    std::thread::sleep(Duration::from_millis(500));
    assert!(of(fake, "deleteForumTopic").is_empty());
    assert_eq!(of(fake, "createForumTopic").len(), 1, "a delete never creates a topic");
}

// The earlier assertion here was "delete makes no Telegram call". It encoded a wrong rule: SPEC 31.1 step 2 and SPEC 28 say
// delete tells the topic, relabels it with the wastebasket and closes it.
#[test]
fn delete_tells_the_topic_relabels_it_with_the_wastebasket_and_closes_it_and_never_deletes_it() {
    with_rig!(fake, sb, POLLING, 50, vec![poll_idle()], {
        let id = new_task(&sb, "doomed");
        wait_for("the topic", Duration::from_secs(10), || of(&fake, "createForumTopic").len() == 1);
        sb.rpc("task.delete", &json!({"selector": id, "confirm": true, "force": true})).unwrap();
        assert_farewell(&fake, 0);
        assert_eq!(body(&since_create(&fake)[1])["name"], "\u{1F5D1} doomed");
    });
}

#[test]
fn purge_of_an_empty_task_follows_the_same_farewell_path() {
    with_rig!(fake, sb, POLLING, 50, vec![poll_idle()], {
        let id = new_task(&sb, "empty");
        wait_for("the topic", Duration::from_secs(10), || of(&fake, "createForumTopic").len() == 1);
        sb.rpc("task.archive", &json!({"selector": id, "force": true})).unwrap();
        wait_for("the close", Duration::from_secs(10), || of(&fake, "closeForumTopic").len() == 1);
        let before = since_create(&fake).len();
        sb.rpc("task.purge", &json!({"confirm": true, "ids": [id]})).unwrap();
        assert_farewell(&fake, before);
    });
}

#[test]
fn a_task_with_no_topic_makes_no_call_on_delete() {
    with_rig!(
        fake,
        sb,
        POLLING,
        50,
        vec![Reply::new("createForumTopic", 500, r#"{"ok":false,"error_code":500,"description":"x"}"#), poll_idle()],
        {
            let id = new_task(&sb, "untopiced");
            wait_for("the failed create", Duration::from_secs(10), || !of(&fake, "createForumTopic").is_empty());
            sb.rpc("task.delete", &json!({"selector": id, "confirm": true, "force": true})).unwrap();
            std::thread::sleep(Duration::from_secs(1));
            assert!(of(&fake, "sendMessage").is_empty() && of(&fake, "closeForumTopic").is_empty());
            assert!(of(&fake, "deleteForumTopic").is_empty());
        }
    );
}

#[test]
fn with_the_switch_off_delete_and_purge_call_nothing_and_no_row_exists() {
    with_rig!(fake, sb, NO_POLL, 50, vec![poll_idle()], {
        let doomed = new_task(&sb, "off-delete");
        let empty = new_task(&sb, "off-purge");
        sb.rpc("task.archive", &json!({"selector": empty, "force": true})).unwrap();
        sb.rpc("task.delete", &json!({"selector": doomed, "confirm": true, "force": true})).unwrap();
        sb.rpc("task.purge", &json!({"confirm": true, "ids": [empty]})).unwrap();
        std::thread::sleep(Duration::from_secs(1));
        assert!(fake.calls().is_empty(), "{:?}", fake.calls());
        let dump = db_dump(&sb);
        assert!(!dump.contains("INSERT INTO channel_outbox"), "an outbox row exists");
        assert!(!dump.contains("INSERT INTO channel_surfaces"), "a topic row exists");
    });
}
