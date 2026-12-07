//! Stage 32, part three: the `/run` menu with inline buttons and their callbacks, against a fake Bot API on loopback.
//! The token and every command are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(20);
const TOPIC: i64 = 501;
const TAP_LINE: &str = "Tap a command to run it.";
const HANDLED: &str = "Already handled";
const NAME: &str = "t7";

static NEXT: AtomicI64 = AtomicI64::new(100);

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

fn rig_with(body: impl FnOnce(&Rig)) {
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
    let config = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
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

/// Stores each command as a reply of the task, oldest first, so the last one is the newest.
fn store(r: &Rig, commands: &[&str]) {
    for c in commands {
        let reply = format!("Run this.\n```sh\n! {c}\n```\n");
        hook(r.sb, &r.t, &json!({"hook_event_name": "Stop", "session_id": r.t.sid, "last_assistant_message": reply}));
    }
}

fn bodies(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

/// Every `sendMessage` text of the topic.
fn texts(fake: &FakeBot) -> Vec<String> {
    bodies(fake, "sendMessage").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

/// The texts of every callback answer, in order.
fn answers(fake: &FakeBot) -> Vec<String> {
    bodies(fake, "answerCallbackQuery").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

fn push(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn text_update(text: &str) -> Value {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": id, "text": text, "from": {"id": 11, "is_bot": false}, "chat": {"id": 22},
        "message_thread_id": TOPIC, "is_topic_message": true});
    json!({"update_id": id, "message": m})
}

fn tap_update(user: i64, chat: i64, thread: i64, message: i64, data: &str) -> Value {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": message, "message_thread_id": thread, "is_topic_message": true, "chat": {"id": chat}});
    let q = json!({"id": format!("cq{id}"), "from": {"id": user, "is_bot": false}, "data": data, "message": m});
    json!({"update_id": id, "callback_query": q})
}

/// Sends `/run` and returns the message id the fake gave the card, and its buttons as (label, data).
fn run_card(r: &Rig, message: i64) -> Vec<(String, String)> {
    quiet(r);
    let sends = bodies(r.fake, "sendMessage").iter().filter(|b| b["text"] == TAP_LINE).count();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    push(r.fake, &[text_update("/run")]);
    let card = poll("the card", || {
        let cards: Vec<Value> = bodies(r.fake, "sendMessage").into_iter().filter(|b| b["text"] == TAP_LINE).collect();
        let card = cards.get(sends)?;
        let rows = card["reply_markup"]["inline_keyboard"].as_array()?;
        Some(
            rows.iter()
                .map(|row| {
                    (row[0]["text"].as_str().unwrap().to_owned(), row[0]["callback_data"].as_str().unwrap().to_owned())
                })
                .collect(),
        )
    });
    // The send thread stores the message id after the reply: wait so that a tap finds it.
    settle();
    card
}

/// Waits until the send thread has sent the mirrored replies: no new `sendMessage` for a while.
fn quiet(r: &Rig) {
    let mut last = usize::MAX; // no-mut: the count of the last look
    let mut calm = 0; // no-mut: looks in a row with no change
    while calm < 8 {
        std::thread::sleep(Duration::from_millis(100));
        let now = texts(r.fake).len();
        calm = if now == last { calm + 1 } else { 0 };
        last = now;
    }
}

fn tap(r: &Rig, message: i64, data: &str) {
    push(r.fake, &[tap_update(11, 22, TOPIC, message, data)]);
}

fn pane(r: &Rig) -> String {
    String::from_utf8_lossy(&r.sb.pane_input(NAME)).into_owned()
}

fn pasted(command: &str) -> String {
    format!("\u{1b}[200~! {command}\u{1b}[201~\n")
}

fn settle() {
    std::thread::sleep(Duration::from_millis(400));
}

fn wait_answers(r: &Rig, n: usize) -> Vec<String> {
    poll("the answers", || (answers(r.fake).len() >= n).then(|| answers(r.fake)))
}

#[test]
fn r01_run_offers_exactly_three_buttons_newest_first() {
    rig_with(|r| {
        store(r, &["echo one", "echo two", "echo three", "echo four"]);
        let card = run_card(r, 5001);
        let labels: Vec<&str> = card.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["echo four", "echo three", "echo two"]);
        for (_, data) in &card {
            assert!(data.len() <= 64 && data.starts_with("r:") && !data.contains("echo"), "{data}");
        }
    });
}

#[test]
fn r02_a_tap_clears_the_buttons_first_then_types_the_command_once() {
    rig_with(|r| {
        store(r, &["echo one", "echo two"]);
        let card = run_card(r, 5001);
        tap(r, 5001, &card[1].1);
        poll("the paste", || (!pane(r).is_empty()).then_some(()));
        let edits = bodies(r.fake, "editMessageReplyMarkup");
        assert_eq!(edits.len(), 1, "the buttons were cleared before the pane got input");
        assert_eq!(
            (edits[0]["message_id"].as_i64(), edits[0]["reply_markup"]["inline_keyboard"].as_array().map(Vec::len)),
            (Some(5001), Some(0))
        );
        assert_eq!(wait_answers(r, 1), ["Running."]);
        settle();
        assert_eq!(pane(r), pasted("echo one"));
        assert_eq!(answers(r.fake).len(), 1);
    });
}

#[test]
fn r03_a_second_tap_on_the_same_button_types_nothing_more() {
    rig_with(|r| {
        store(r, &["echo one"]);
        let card = run_card(r, 5001);
        tap(r, 5001, &card[0].1);
        wait_answers(r, 1);
        tap(r, 5001, &card[0].1);
        assert_eq!(wait_answers(r, 2), ["Running.", HANDLED]);
        settle();
        assert_eq!(pane(r), pasted("echo one"));
    });
}

#[test]
fn r04_forged_taps_are_handled_and_the_card_stays_open_for_the_real_message() {
    rig_with(|r| {
        store(r, &["echo one", "echo two"]);
        let card = run_card(r, 5001);
        let id = card[0].1.split(':').nth(1).unwrap().to_owned();
        // no-mut: the forged callbacks are pushed on
        let mut batch = vec![
            tap_update(11, 22, TOPIC, 5001, "r:987654:0"),
            tap_update(11, 22, TOPIC, 5001, &format!("r:{id}:7")),
            tap_update(11, 22, TOPIC, 5001, "garbage"),
            tap_update(11, 22, TOPIC, 5001, ""),
            tap_update(11, 22, 777, 5001, &card[0].1),
            tap_update(11, 22, TOPIC, 6002, &card[0].1),
            tap_update(11, 22, TOPIC, 5001, &"x".repeat(80)),
        ];
        batch.push(tap_update(11, 22, TOPIC, 5001, &card[0].1));
        push(r.fake, &batch);
        let got = wait_answers(r, 8);
        assert_eq!(got[..7], [HANDLED; 7]);
        assert_eq!(got[7], "Running.");
        settle();
        assert_eq!(pane(r), pasted("echo two"));
        assert_eq!(bodies(r.fake, "editMessageReplyMarkup").len(), 1);
    });
}

#[test]
fn r05_a_foreign_sender_or_chat_gets_no_answer_and_changes_nothing() {
    rig_with(|r| {
        store(r, &["echo one"]);
        let card = run_card(r, 5001);
        let batch = [
            tap_update(12, 22, TOPIC, 5001, &card[0].1),
            tap_update(11, 23, TOPIC, 5001, &card[0].1),
            tap_update(11, 22, TOPIC, 5001, &card[0].1),
        ];
        push(r.fake, &batch);
        assert_eq!(wait_answers(r, 1), ["Running."]);
        settle();
        assert_eq!(answers(r.fake).len(), 1);
        assert_eq!(pane(r), pasted("echo one"));
        assert_eq!(bodies(r.fake, "editMessageReplyMarkup").len(), 1);
    });
}

#[test]
fn r06_run_with_no_stored_command_says_so_and_makes_no_card() {
    rig_with(|r| {
        push(r.fake, &[text_update("/run")]);
        poll("the line", || texts(r.fake).iter().any(|t| t == "No recent command to run.").then_some(()));
        assert!(!texts(r.fake).iter().any(|t| t == TAP_LINE));
    });
}

#[test]
fn r07_a_tap_while_claude_works_runs_nothing_and_says_so() {
    rig_with(|r| {
        store(r, &["echo one"]);
        let card = run_card(r, 5001);
        hook(r.sb, &r.t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": r.t.sid, "prompt": "go"}));
        poll("WORKING", || (field(r.sb, &r.t.id, "turn") == "WORKING").then_some(()));
        tap(r, 5001, &card[0].1);
        let line = "Claude is working. Send /esc first. Nothing was run.";
        poll("the line", || texts(r.fake).iter().any(|t| t == line).then_some(()));
        assert_eq!(wait_answers(r, 1), ["Not run."]);
        settle();
        assert_eq!(pane(r), "");
    });
}

#[test]
fn r08_a_second_run_replaces_the_first_card() {
    rig_with(|r| {
        store(r, &["echo one"]);
        let old = run_card(r, 5001);
        let new = run_card(r, 5002);
        poll("the old buttons cleared", || {
            bodies(r.fake, "editMessageReplyMarkup").iter().any(|b| b["message_id"] == 5001).then_some(())
        });
        tap(r, 5001, &old[0].1);
        assert_eq!(wait_answers(r, 1), [HANDLED]);
        tap(r, 5002, &new[0].1);
        assert_eq!(wait_answers(r, 2), [HANDLED, "Running."]);
        settle();
        assert_eq!(pane(r), pasted("echo one"));
    });
}

#[test]
fn r09_a_command_line_is_only_a_redacted_label_and_the_pane_gets_the_exact_command() {
    rig_with(|r| {
        let key = format!("{}{}", "abcdef012345", "6789abcdef");
        let command = format!("echo Bearer {key}");
        store(r, &[&command]);
        let card = run_card(r, 5001);
        assert_eq!(card[0].0, "echo Bearer [redacted]");
        tap(r, 5001, &card[0].1);
        wait_answers(r, 1);
        settle();
        assert_eq!(pane(r), pasted(&command));
        for c in r.fake.calls() {
            assert!(!c.body.contains(&key) && !c.path.contains(&key), "{}", c.method);
        }
        let mut files = Vec::new(); // no-mut: the walk collects
        walk(r.sb.root(), &mut files);
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with("claude-input-") || name.contains(".db") {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            assert!(!String::from_utf8_lossy(&bytes).contains(&key), "{}", path.display());
        }
    });
}

fn walk(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, found);
        } else {
            found.push(p);
        }
    }
}
