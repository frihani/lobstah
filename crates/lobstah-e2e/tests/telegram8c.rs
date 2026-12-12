//! Stage 33, third file: presence routing. A tmux wrapper in the sandbox answers `list-clients` from a file and logs it.
//! The token and the secret are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const TOPIC: &str = r#"{"ok":true,"result":{"message_thread_id":501}}"#;
const SENT: &str = r#"{"ok":true,"result":{"message_id":7001}}"#;
const LIMIT: Duration = Duration::from_secs(30);
const NOTE: &str = "Claude asks for permission in the terminal:";
const CARD: &str = "Claude asks for permission:\n";
const ON: &str = "telegram:\n  enabled: true\n  poll: true\n  permission_cards: true\n  user_id: 11\n  chat_id: 22\n";
const OFF: &str = "telegram:\n  enabled: true\n  poll: true\n  permission_cards: false\n  user_id: 11\n  chat_id: 22\n";

struct Rig<'a> {
    fake: &'a FakeBot,
    sb: &'a Sandbox,
    id: String,
    runtime_id: String,
    sid: String,
}

fn now_s() -> i64 {
    i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()).unwrap()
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

/// Puts a `tmux` script in front of the real one. `list-clients` prints `clients.out` and is logged to `clients.log`.
fn wrap_tmux(sb: &Sandbox) {
    let link = sb.root().join("p").join("tmux");
    let real = std::fs::read_link(&link).unwrap();
    std::fs::remove_file(&link).unwrap();
    let root = sb.root().display();
    let script = format!(
        "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = list-clients ]; then\n    printf '%s\\n' \"$*\" >> {root}/clients.log\n    while read -r line; do printf '%s\\n' \"$line\"; done < {root}/clients.out 2>/dev/null\n    exit 0\n  fi\ndone\nexec {} \"$@\"\n",
        real.display()
    );
    std::fs::write(&link, script).unwrap();
    std::fs::set_permissions(&link, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn activity(sb: &Sandbox, at: i64) {
    std::fs::write(sb.root().join("clients.out"), format!("{at}\n")).unwrap();
}

fn client_queries(sb: &Sandbox) -> Vec<String> {
    let log = std::fs::read_to_string(sb.root().join("clients.log")).unwrap_or_default();
    log.lines().filter(|l| l.contains("client_activity")).map(str::to_owned).collect()
}

fn rig(config: &str, body: impl FnOnce(&Rig)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let script = vec![
        Reply::new("getMe", 200, ME),
        Reply::new("createForumTopic", 200, TOPIC).times(1),
        Reply::new("getUpdates", 200, EMPTY).held(300),
    ];
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin)
        .with_telegram_api_base(&fake.base())
        .with_telegram_backoff_ms(100)
        .with_env("LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS", "1500");
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    wrap_tmux(&sb);
    let _daemon = common::started(&sb);
    let cwd = sb.root().join("w").join("t8c");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(&sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let runtime_id = at["runtime_id"].as_str().unwrap().to_owned();
    poll("the fake claude", || {
        std::fs::read_to_string(sb.root().join("claude-argv.log")).is_ok_and(|l| l.contains("---")).then_some(())
    });
    let start = json!({"hook_event_name": "SessionStart", "session_id": sid, "source": "startup"});
    assert_eq!(sb.hook(&id, &runtime_id, &start).unwrap(), Some(0));
    poll("LIVE", || (field(&sb, &id, "runtime") == "LIVE").then_some(()));
    if config.contains("permission_cards: true") {
        poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    }
    body(&Rig { fake: &fake, sb: &sb, id, runtime_id, sid });
}

fn sent(fake: &FakeBot, starts: &str) -> Vec<Value> {
    let all = fake.calls().into_iter().filter(|c| c.method == "sendMessage");
    let bodies: Vec<Value> = all.map(|c| serde_json::from_str(&c.body).unwrap()).collect();
    bodies.into_iter().filter(|b| b["text"].as_str().unwrap().starts_with(starts)).collect()
}

fn payload(r: &Rig, command: &str) -> Value {
    let input = json!({"command": command, "description": "do not show this"});
    json!({"hook_event_name": "PermissionRequest", "session_id": r.sid, "tool_name": "Bash", "tool_input": input})
}

/// A request that gets a card: the hook waits in a thread until the card shows, then until the short expiry ends it.
fn card_for(r: &Rig, name: &str) -> Value {
    r.fake.push_front(Reply::new("sendMessage", 200, SENT).times(1));
    let before = sent(r.fake, CARD).len();
    let body = payload(r, "ls -la");
    std::thread::scope(|s| {
        let h = s.spawn(|| r.sb.hook_stdout(name, &r.id, &r.runtime_id, &body).unwrap());
        let card = poll("the card", || sent(r.fake, CARD).get(before).cloned());
        let (code, out) = h.join().unwrap();
        assert_eq!((code, out.as_str()), (Some(0), ""), "the expired card decides nothing");
        card
    })
}

#[test]
fn p2_a_window_of_zero_turns_presence_off_and_the_card_arrives() {
    rig(&format!("{ON}recovery:\n  terminal_presence: 0\n"), |r| {
        activity(r.sb, now_s());
        let card = card_for(r, "z1");
        assert!(card["reply_markup"]["inline_keyboard"].is_array());
        assert!(sent(r.fake, NOTE).is_empty());
        assert!(client_queries(r.sb).is_empty(), "a zero window starts no tmux query");
    });
}

#[test]
fn p3_with_the_switch_off_nothing_is_sent_and_tmux_is_not_asked() {
    rig(OFF, |r| {
        activity(r.sb, now_s());
        let out = r.sb.hook_stdout("o1", &r.id, &r.runtime_id, &payload(r, "ls")).unwrap();
        assert_eq!((out.0, out.1.as_str()), (Some(0), ""));
        std::thread::sleep(Duration::from_millis(500));
        assert!(r.fake.calls().iter().all(|c| c.method != "sendMessage"));
        assert!(client_queries(r.sb).is_empty(), "{:?}", client_queries(r.sb));
    });
}

#[test]
fn p1_a_client_with_recent_input_gets_a_note_and_an_old_one_gets_a_card() {
    rig(ON, |r| {
        activity(r.sb, now_s());
        r.fake.push_front(Reply::new("sendMessage", 200, SENT).times(1));
        let secret = format!("{}{}", "sk-ant-", "api03-ABCDEFGHIJKLMNOPQRSTUV");
        let out = r.sb.hook_stdout("n1", &r.id, &r.runtime_id, &payload(r, &format!("echo {secret}"))).unwrap();
        assert_eq!((out.0, out.1.as_str()), (Some(0), ""), "the hook returns at once");
        let notes = poll("the note", || Some(sent(r.fake, NOTE)).filter(|n| !n.is_empty()));
        std::thread::sleep(Duration::from_millis(500));
        let all = r.fake.calls().iter().filter(|c| c.method == "sendMessage").count();
        assert_eq!((notes.len(), all), (1, 1), "exactly one message");
        assert!(notes[0].get("reply_markup").is_none(), "{}", notes[0]);
        let text = notes[0]["text"].as_str().unwrap();
        assert!(text.contains("[redacted]") && !text.contains(&secret), "{text}");
        assert_eq!(notes[0]["message_thread_id"], 501);
        assert_ne!(field(r.sb, &r.id, "turn"), "PERMISSION");
        assert!(!client_queries(r.sb).is_empty(), "the daemon asked tmux");
        activity(r.sb, now_s() - 10_000);
        let card = card_for(r, "n2");
        let rows = card["reply_markup"]["inline_keyboard"].as_array().unwrap();
        assert_eq!(rows.iter().map(|r| r.as_array().unwrap().len()).sum::<usize>(), 2, "two buttons");
        assert_eq!(sent(r.fake, NOTE).len(), 1, "no second note");
    });
}
