//! Stage 36, part two: the end of a question card (expiry, Stop), the daemon log and the presence note.
//! The token, the question text and the secret are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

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
const ANSWERED: &str = "Already answered.";
const NOTE: &str = "Claude asks a question in the terminal:";
const NAME: &str = "t11b";
const QUESTION: &str = "Which database should we use for the zebra service?";
const LABELS: [&str; 3] = ["Postgres zebra", "Option B (\u{e9})", "SQLite zebra"];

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

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    ShortExpiry,
    FakeClients,
}

fn rig_with(mode: Mode, body: impl FnOnce(&Rig)) {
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
    let mut sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100); // no-mut: the env may grow
    if mode == Mode::ShortExpiry {
        sb = sb.with_env("LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS", "2000");
    }
    let config = "telegram:\n  enabled: true\n  poll: true\n  permission_cards: true\n  user_id: 11\n  chat_id: 22\n";
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    if mode == Mode::FakeClients {
        wrap_tmux(&sb);
    }
    let _d = common::started(&sb);
    let t = started(&sb);
    poll("the topic", || fake.calls().iter().any(|c| c.method == "createForumTopic").then_some(()));
    body(&Rig { fake: &fake, sb: &sb, t });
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

fn now_s() -> i64 {
    i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()).unwrap()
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
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    t
}

fn bodies(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn answers(fake: &FakeBot) -> Vec<String> {
    bodies(fake, "answerCallbackQuery").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

fn push(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn tap(r: &Rig, message: i64, data: &str) {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": message, "message_thread_id": TOPIC, "is_topic_message": true, "chat": {"id": 22}});
    let q = json!({"id": format!("cq{id}"), "from": {"id": 11, "is_bot": false}, "data": data, "message": m});
    push(r.fake, &[json!({"update_id": id, "callback_query": q})]);
}

fn settle() {
    std::thread::sleep(Duration::from_millis(400));
}

fn wait_answers(r: &Rig, n: usize) -> Vec<String> {
    poll("the answers", || (answers(r.fake).len() >= n).then(|| answers(r.fake)))
}

type Hook<'s> = ScopedJoinHandle<'s, (Option<i32>, String)>;

/// Question cards sent so far.
fn cards(fake: &FakeBot) -> Vec<Value> {
    bodies(fake, "sendMessage")
        .into_iter()
        .filter(|b| b["text"].as_str().unwrap().starts_with("Claude asks:"))
        .collect()
}

fn options() -> Value {
    json!([
        {"label": LABELS[0], "description": format!("fast, key {}", fake_secret())},
        {"label": LABELS[1], "description": "middle walrus"},
        {"label": LABELS[2], "description": "small walrus"},
    ])
}

fn one_question(question: &str) -> Value {
    json!([{"question": question, "header": "DB", "multiSelect": false, "options": options()}])
}

fn event(r: &Rig, questions: &Value) -> Value {
    let input = json!({"questions": questions});
    json!({"hook_event_name": "PreToolUse", "session_id": r.t.sid, "tool_name": "AskUserQuestion", "tool_input": input})
}

/// Runs the real `lobstah hook` for a question in a thread. Returns it, the card and its buttons as data.
fn ask<'s, 'e: 's>(
    r: &'s Rig<'e>,
    s: &'s Scope<'s, 'e>,
    message: i64,
    questions: &Value,
) -> (Hook<'s>, Value, Vec<String>) {
    let before = cards(r.fake).len();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    let payload = event(r, questions);
    let name = format!("q{}", HOOKS.fetch_add(1, Ordering::SeqCst));
    let handle = s.spawn(move || r.sb.hook_stdout(&name, &r.t.id, &r.t.runtime_id, &payload).unwrap());
    let card = poll("the card", || cards(r.fake).get(before).cloned());
    settle();
    let data = card["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap().iter().map(|b| b["callback_data"].as_str().unwrap().to_owned()))
        .collect();
    (handle, card, data)
}

fn finish(h: Hook) -> (Option<i32>, String) {
    let start = Instant::now();
    while !h.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(40), "the hook did not return");
        std::thread::sleep(Duration::from_millis(50));
    }
    h.join().unwrap()
}

fn fake_secret() -> String {
    ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat()
}

#[test]
fn q08_an_expired_card_gives_no_decision_and_a_late_tap_is_already_answered() {
    rig_with(Mode::ShortExpiry, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = ask(r, s, 7008, &one_question(QUESTION));
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            tap(r, 7008, &data[0]);
            assert_eq!(wait_answers(r, 1), [ANSWERED]);
        });
    });
}

#[test]
fn q09_a_stop_while_pending_cancels_and_the_hook_prints_nothing() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = ask(r, s, 7009, &one_question(QUESTION));
            hook_stop(r);
            let (code, out) = finish(hook);
            assert_eq!((code, out.as_str()), (Some(0), ""));
            tap(r, 7009, &data[0]);
            assert_eq!(wait_answers(r, 1), [ANSWERED]);
        });
    });
}

fn hook_stop(r: &Rig) {
    hook(r.sb, &r.t, &json!({"hook_event_name": "Stop", "session_id": r.t.sid}));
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
fn q10_no_question_text_reaches_a_daemon_log() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = ask(r, s, 7010, &one_question(QUESTION));
            tap(r, 7010, &data[1]);
            finish(hook);
            wait_answers(r, 1);
            let logs = poll("a daemon log", || {
                let text = daemon_logs(r.sb);
                (!text.is_empty()).then_some(text)
            });
            for secret in [QUESTION, LABELS[0], LABELS[1], LABELS[2], "fast, key", "zebra", "walrus", "abcdefghij"] {
                assert!(!logs.contains(secret), "the log holds {secret}");
            }
            let calls = r.fake.calls();
            assert_eq!(calls.iter().filter(|c| c.body.contains("abcdefghij")).count(), 0, "no body holds the secret");
            assert_eq!(calls.iter().filter(|c| c.body.contains("walrus")).count(), 1, "only the card holds the text");
        });
    });
}

#[test]
fn q11_a_present_terminal_gets_a_note_and_an_absent_one_gets_a_card() {
    rig_with(Mode::FakeClients, |r| {
        std::thread::scope(|s| {
            activity(r.sb, now_s());
            r.fake.push_front(Reply::new("sendMessage", 200, r#"{"ok":true,"result":{"message_id":7011}}"#).times(1));
            let secret = fake_secret();
            let questions = one_question(&format!("Which key {secret} do we use?"));
            let out = r.sb.hook_stdout("n1", &r.t.id, &r.t.runtime_id, &event(r, &questions)).unwrap();
            assert_eq!((out.0, out.1.as_str()), (Some(0), ""), "the hook returns at once");
            let notes = poll("the note", || {
                let all = bodies(r.fake, "sendMessage");
                Some(all).filter(|n| !n.is_empty())
            });
            settle();
            let all = bodies(r.fake, "sendMessage");
            assert_eq!((notes.len(), all.len()), (1, 1), "exactly one message");
            assert!(all[0].get("reply_markup").is_none(), "{}", all[0]);
            let text = all[0]["text"].as_str().unwrap();
            assert!(text.starts_with(NOTE), "{text}");
            assert!(text.contains("[redacted]") && !text.contains("abcdefghij"), "{text}");
            assert_eq!(all[0]["message_thread_id"], TOPIC);
            assert_ne!(field(r.sb, &r.t.id, "turn"), "QUESTION");
            assert!(!client_queries(r.sb).is_empty(), "the daemon asked tmux");
            activity(r.sb, now_s() - 10_000);
            let (hook, card, data) = ask(r, s, 7012, &one_question(QUESTION));
            assert!(card["reply_markup"]["inline_keyboard"].as_array().is_some_and(|rows| !rows.is_empty()));
            assert_eq!(data.len(), 3, "one button per option");
            assert!(!bodies(r.fake, "sendMessage")[1]["text"].as_str().unwrap().starts_with(NOTE));
            assert_eq!(field(r.sb, &r.t.id, "turn"), "QUESTION");
            tap(r, 7012, &data[0]);
            finish(hook);
        });
    });
}
