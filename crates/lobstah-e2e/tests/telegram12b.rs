//! Stage 37, part two: the presence note and the daemon log of a plan approval card.
//! The token, the plan and the secret are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(20);
const TOPIC: i64 = 501;
const NAME: &str = "t12b";
const PATH: &str = "/work/plans/zebra-plan.md";
const ASK: &str = "Claude asks to approve a plan:";
const NOTE: &str = "Claude asks to approve a plan in the terminal.";

static NEXT: AtomicI64 = AtomicI64::new(100);
static HOOKS: AtomicI64 = AtomicI64::new(0);

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

struct Rig<'a> {
    fake: &'a FakeBot,
    sb: &'a Sandbox,
    t: Task,
}

fn rig(body: impl FnOnce(&Rig)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let topic = r#"{"ok":true,"result":{"message_thread_id":501}}"#;
    let script = vec![
        Reply::new("getMe", 200, ME),
        Reply::new("createForumTopic", 200, topic).times(1),
        Reply::new("getUpdates", 200, EMPTY).held(300),
    ];
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let config = "telegram:\n  enabled: true\n  poll: true\n  permission_cards: true\n  user_id: 11\n  chat_id: 22\n";
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    wrap_tmux(&sb);
    let _d = common::started(&sb);
    let t = started(&sb);
    poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    body(&Rig { fake: &fake, sb: &sb, t });
}

/// Puts a `tmux` script in front of the real one. Any `list-clients` call prints `clients.out` and is logged.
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

fn started(sb: &Sandbox) -> Task {
    let cwd = sb.root().join("w").join(NAME);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let t = Task { id, runtime_id: at["runtime_id"].as_str().unwrap().to_owned(), sid };
    poll("the fake claude", || {
        std::fs::read_to_string(sb.root().join("claude-argv.log")).is_ok_and(|l| l.contains("---")).then_some(())
    });
    let start = json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"});
    assert_eq!(sb.hook(&t.id, &t.runtime_id, &start).unwrap(), Some(0));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    t
}

fn bodies(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn answers(fake: &FakeBot) -> Vec<String> {
    bodies(fake, "answerCallbackQuery").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

fn tap(r: &Rig, message: i64, data: &str) {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": message, "message_thread_id": TOPIC, "is_topic_message": true, "chat": {"id": 22}});
    let q = json!({"id": format!("cq{id}"), "from": {"id": 11, "is_bot": false}, "data": data, "message": m});
    let body = json!({"ok": true, "result": [{"update_id": id, "callback_query": q}]}).to_string();
    r.fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

type Hook<'s> = ScopedJoinHandle<'s, (Option<i32>, String)>;

fn cards(fake: &FakeBot) -> Vec<Value> {
    bodies(fake, "sendMessage").into_iter().filter(|b| b["text"].as_str().unwrap().starts_with(ASK)).collect()
}

fn fake_secret() -> String {
    ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat()
}

fn zebra_event(r: &Rig) -> Value {
    let plan = format!("Step one: add the zebra cache.\n  Step two: key {}\nStep three: ship walrus", fake_secret());
    let input =
        json!({"plan": plan, "planFilePath": PATH, "allowedPrompts": [{"tool": "Bash", "prompt": "run tests"}]});
    json!({"hook_event_name": "PermissionRequest", "session_id": r.t.sid, "tool_name": "ExitPlanMode", "tool_input": input})
}

/// Runs the real `lobstah hook` for the plan in a thread. Returns it, the card and its buttons' data.
fn ask<'s, 'e: 's>(r: &'s Rig<'e>, s: &'s Scope<'s, 'e>, message: i64) -> (Hook<'s>, Value, Vec<String>) {
    let before = cards(r.fake).len();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    let payload = zebra_event(r);
    let name = format!("p{}", HOOKS.fetch_add(1, Ordering::SeqCst));
    let handle = s.spawn(move || r.sb.hook_stdout(&name, &r.t.id, &r.t.runtime_id, &payload).unwrap());
    let card = poll("the card", || cards(r.fake).get(before).cloned());
    std::thread::sleep(Duration::from_millis(500));
    let rows = card["reply_markup"]["inline_keyboard"].as_array().unwrap();
    let data =
        rows.iter().flat_map(|row| row.as_array().unwrap()).map(|b| b["callback_data"].as_str().unwrap().to_owned());
    (handle, card.clone(), data.collect())
}

fn finish(h: Hook) -> (Option<i32>, String) {
    let start = Instant::now();
    while !h.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(40), "the hook did not return");
        std::thread::sleep(Duration::from_millis(50));
    }
    h.join().unwrap()
}

/// The text of every daemon log file of the sandbox.
fn daemon_logs(sb: &Sandbox) -> String {
    let mut all = String::new(); // no-mut: the text grows
    for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with("daemon") {
            all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    all
}

#[test]
fn a10_a_fresh_terminal_gets_a_note_and_an_old_one_gets_the_card() {
    rig(|r| {
        std::thread::scope(|s| {
            activity(r.sb, now_s());
            r.fake.push_front(Reply::new("sendMessage", 200, r#"{"ok":true,"result":{"message_id":7110}}"#).times(1));
            let out = r.sb.hook_stdout("n1", &r.t.id, &r.t.runtime_id, &zebra_event(r)).unwrap();
            assert_eq!((out.0, out.1.as_str()), (Some(0), ""), "the hook returns at once");
            poll("the note", || Some(()).filter(|()| !bodies(r.fake, "sendMessage").is_empty()));
            std::thread::sleep(Duration::from_millis(500));
            let all = bodies(r.fake, "sendMessage");
            assert_eq!(all.len(), 1);
            assert!(all[0].get("reply_markup").is_none() && all[0]["text"] == NOTE, "{}", all[0]);
            assert_ne!(field(r.sb, &r.t.id, "turn"), "PERMISSION");
            let log = std::fs::read_to_string(r.sb.root().join("clients.log")).unwrap_or_default();
            assert!(log.lines().any(|l| l.contains("client_activity")), "the daemon asked tmux");
            activity(r.sb, now_s() - 10_000);
            let (hook, card, data) = ask(r, s, 7111);
            assert_eq!(data.len(), 2);
            assert!(card["text"].as_str().unwrap().starts_with(ASK));
            assert_eq!(field(r.sb, &r.t.id, "turn"), "PERMISSION");
            tap(r, 7111, &data[0]);
            finish(hook);
        });
    });
}

#[test]
fn a11_no_plan_text_beyond_the_card_reaches_a_request_or_a_log() {
    rig(|r| {
        std::thread::scope(|s| {
            let (hook, card, data) = ask(r, s, 7112);
            assert!(card["text"].as_str().unwrap().contains("zebra"), "the fixture holds the word");
            tap(r, 7112, &data[0]);
            finish(hook);
            poll("the answers", || (!answers(r.fake).is_empty()).then_some(()));
            let logs = poll("a daemon log", || Some(daemon_logs(r.sb)).filter(|t| !t.is_empty()));
            for word in ["zebra", "walrus", "abcdefghij", PATH, "Step two", "run tests"] {
                assert!(!logs.contains(word), "the log holds {word}");
            }
            let calls = r.fake.calls();
            let count = |w: &str| calls.iter().filter(|c| c.body.contains(w)).count();
            let seen = (count("abcdefghij"), count("walrus"), count("zebra-plan.md"), count("run tests"));
            assert_eq!(seen, (0, 1, 1, 0));
        });
    });
}
