//! Stage 34: the reopen card for a text sent into a done or archived topic, against a fake Bot API on loopback.
//! The token and every text are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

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
const DONE_LINE: &str = "This task is marked done.";
const ARCHIVED_LINE: &str = "This task is archived.";
const HANDLED: &str = "Already handled";
const NAME: &str = "t9";
const WORD: &str = "zebrafinch7q";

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

fn bodies(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn texts(fake: &FakeBot) -> Vec<String> {
    bodies(fake, "sendMessage").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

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

/// Waits until the send thread has sent everything queued: no new `sendMessage` for a while.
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

fn settle() {
    std::thread::sleep(Duration::from_millis(400));
}

/// Sends `text` into the topic and returns the card buttons as (label, data). The fake gives the card `message`.
fn offer(r: &Rig, message: i64, line: &str, text: &str) -> Vec<(String, String)> {
    quiet(r);
    let sends = bodies(r.fake, "sendMessage").iter().filter(|b| b["text"] == line).count();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    push(r.fake, &[text_update(text)]);
    let card = poll("the card", || {
        let cards: Vec<Value> = bodies(r.fake, "sendMessage").into_iter().filter(|b| b["text"] == line).collect();
        let rows = cards.get(sends)?["reply_markup"]["inline_keyboard"].as_array()?;
        Some(
            rows.iter()
                .flat_map(|row| row.as_array().unwrap().iter())
                .map(|b| (b["text"].as_str().unwrap().to_owned(), b["callback_data"].as_str().unwrap().to_owned()))
                .collect(),
        )
    });
    // The send thread stores the message id after the reply: wait so that a tap finds it.
    settle();
    card
}

fn tap(r: &Rig, message: i64, data: &str) {
    push(r.fake, &[tap_update(11, 22, TOPIC, message, data)]);
}

fn pane(r: &Rig) -> String {
    String::from_utf8_lossy(&r.sb.pane_input(NAME)).into_owned()
}

fn pasted(text: &str) -> String {
    format!("\u{1b}[200~{text}\u{1b}[201~\n")
}

fn wait_answers(r: &Rig, n: usize) -> Vec<String> {
    poll("the answers", || (answers(r.fake).len() >= n).then(|| answers(r.fake)))
}

fn lifecycle(r: &Rig) -> String {
    field(r.sb, &r.t.id, "lifecycle")
}

fn done(r: &Rig) {
    r.sb.rpc("task.complete", &json!({"selector": r.t.id, "force": true})).unwrap();
    assert_eq!(lifecycle(r), "DONE");
}

/// Waits for the resumed session, then plays its `SessionStart` so the queued text is pasted.
fn resume(r: &Rig) {
    poll("STARTING", || (field(r.sb, &r.t.id, "runtime") == "STARTING").then_some(()));
    std::thread::sleep(Duration::from_millis(1000));
    hook(r.sb, &r.t, &json!({"hook_event_name": "SessionStart", "session_id": r.t.sid, "source": "resume"}));
}

fn wait_pane(r: &Rig, want: &str) {
    poll("the paste", || (pane(r).len() >= want.len()).then_some(()));
    settle();
    assert_eq!(pane(r), want);
}

#[test]
fn o1_a_text_into_a_done_topic_makes_one_card_with_two_buttons_and_sends_nothing() {
    rig_with(|r| {
        done(r);
        let card = offer(r, 5001, DONE_LINE, WORD);
        let labels: Vec<&str> = card.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["Reopen & Continue", "Cancel"]);
        for (_, data) in &card {
            assert!(data.len() <= 64 && data.starts_with("r:") && !data.contains(WORD), "{data}");
        }
        settle();
        assert_eq!(texts(r.fake).iter().filter(|t| *t == DONE_LINE).count(), 1);
        assert_eq!((pane(r).as_str(), lifecycle(r).as_str()), ("", "DONE"));
    });
}

#[test]
fn o2_reopen_and_continue_reopens_clears_the_buttons_and_sends_the_text_once() {
    rig_with(|r| {
        done(r);
        let card = offer(r, 5001, DONE_LINE, WORD);
        tap(r, 5001, &card[0].1);
        assert_eq!(wait_answers(r, 1), ["Reopened."]);
        poll("OPEN", || (lifecycle(r) == "OPEN").then_some(()));
        resume(r);
        wait_pane(r, &pasted(WORD));
        let edits = bodies(r.fake, "editMessageReplyMarkup");
        assert_eq!(edits.len(), 1);
        assert_eq!(
            (edits[0]["message_id"].as_i64(), edits[0]["reply_markup"]["inline_keyboard"].as_array().map(Vec::len)),
            (Some(5001), Some(0))
        );
        assert_eq!(answers(r.fake).len(), 1);
        let log = std::fs::read_to_string(r.sb.root().join("claude-argv.log")).unwrap();
        let blocks: Vec<&str> = log.split("---\n").filter(|b| !b.trim().is_empty()).collect();
        let last: Vec<&str> = blocks.last().unwrap().lines().collect();
        let at = last.iter().position(|l| *l == "--resume").unwrap();
        assert_eq!(last[at + 1], r.t.sid);
        assert!(!blocks.last().unwrap().contains(WORD));
    });
}

#[test]
fn o3_cancel_sends_nothing_and_the_task_stays_done() {
    rig_with(|r| {
        done(r);
        let card = offer(r, 5001, DONE_LINE, WORD);
        tap(r, 5001, &card[1].1);
        assert_eq!(wait_answers(r, 1), ["Not reopened. Nothing was sent."]);
        settle();
        assert_eq!((pane(r).as_str(), lifecycle(r).as_str()), ("", "DONE"));
        assert_eq!(bodies(r.fake, "editMessageReplyMarkup").len(), 1);
    });
}

#[test]
fn o4_a_second_tap_after_a_reopen_is_handled_and_sends_nothing_more() {
    rig_with(|r| {
        done(r);
        let card = offer(r, 5001, DONE_LINE, WORD);
        tap(r, 5001, &card[0].1);
        wait_answers(r, 1);
        resume(r);
        wait_pane(r, &pasted(WORD));
        tap(r, 5001, &card[0].1);
        tap(r, 5001, &card[1].1);
        assert_eq!(wait_answers(r, 3), ["Reopened.", HANDLED, HANDLED]);
        settle();
        assert_eq!(pane(r), pasted(WORD));
    });
}

#[test]
fn o5_a_newer_text_cancels_the_older_card_so_one_tap_sends_one_text() {
    rig_with(|r| {
        done(r);
        let second_word = "quokka8r";
        let first = offer(r, 5001, DONE_LINE, WORD);
        let second = offer(r, 5002, DONE_LINE, second_word);
        poll("the old buttons cleared", || {
            bodies(r.fake, "editMessageReplyMarkup").iter().any(|b| b["message_id"] == 5001).then_some(())
        });
        tap(r, 5001, &first[0].1);
        assert_eq!(wait_answers(r, 1), [HANDLED]);
        settle();
        assert_eq!((pane(r).as_str(), lifecycle(r).as_str()), ("", "DONE"));
        tap(r, 5002, &second[0].1);
        assert_eq!(wait_answers(r, 2), [HANDLED, "Reopened."]);
        resume(r);
        wait_pane(r, &pasted(second_word));
    });
}

#[test]
fn o6_an_archived_task_reads_archived() {
    rig_with(|r| {
        r.sb.rpc("task.archive", &json!({"selector": r.t.id, "force": true})).unwrap();
        let card = offer(r, 5001, ARCHIVED_LINE, WORD);
        assert_eq!(card.len(), 2);
        assert!(!texts(r.fake).iter().any(|t| t == DONE_LINE));
        assert_eq!(lifecycle(r), "ARCHIVED");
    });
}

#[test]
fn o7_forged_taps_and_foreign_senders_change_nothing_then_a_real_tap_works() {
    rig_with(|r| {
        done(r);
        let card = offer(r, 5001, DONE_LINE, WORD);
        let id = card[0].1.split(':').nth(1).unwrap().to_owned();
        let batch = [
            tap_update(11, 22, TOPIC, 5001, "r:987654:0"),
            tap_update(11, 22, 777, 5001, &card[0].1),
            tap_update(11, 22, TOPIC, 6002, &card[0].1),
            tap_update(11, 22, TOPIC, 5001, &format!("r:{id}:7")),
            tap_update(12, 22, TOPIC, 5001, &card[0].1),
            tap_update(11, 23, TOPIC, 5001, &card[0].1),
        ];
        push(r.fake, &batch);
        assert_eq!(wait_answers(r, 4), [HANDLED; 4]);
        settle();
        assert_eq!(answers(r.fake).len(), 4);
        assert_eq!((pane(r).as_str(), lifecycle(r).as_str()), ("", "DONE"));
        tap(r, 5001, &card[0].1);
        assert_eq!(wait_answers(r, 5)[4], "Reopened.");
        resume(r);
        wait_pane(r, &pasted(WORD));
    });
}

#[test]
fn o8_the_text_is_in_no_request_and_no_daemon_file_outside_the_pane_and_sqlite() {
    rig_with(|r| {
        done(r);
        let card = offer(r, 5001, DONE_LINE, WORD);
        tap(r, 5001, &card[0].1);
        wait_answers(r, 1);
        resume(r);
        wait_pane(r, &pasted(WORD));
        for c in r.fake.calls() {
            assert!(!c.body.contains(WORD) && !c.path.contains(WORD), "{}", c.method);
        }
        let mut files = Vec::new(); // no-mut: the walk collects
        let logs: Vec<_> = std::fs::read_dir(r.sb.root())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("daemon"))
            .collect();
        assert!(!logs.is_empty() && logs.iter().any(|e| e.metadata().is_ok_and(|m| m.len() > 0)), "no daemon log");
        walk(r.sb.root(), &mut files);
        for path in files {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with("claude-input-") || name.contains(".db") {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap_or_default();
            assert!(!String::from_utf8_lossy(&bytes).contains(WORD), "{}", path.display());
        }
    });
}

#[test]
fn o9_a_tap_after_another_reopen_is_handled_sends_nothing_and_clears_the_buttons() {
    rig_with(|r| {
        done(r);
        let card = offer(r, 5001, DONE_LINE, WORD);
        r.sb.rpc("task.reopen", &json!({"selector": r.t.id})).unwrap();
        tap(r, 5001, &card[0].1);
        assert_eq!(wait_answers(r, 1), [HANDLED]);
        settle();
        assert_eq!((pane(r).as_str(), lifecycle(r).as_str()), ("", "OPEN"));
        assert_eq!(bodies(r.fake, "editMessageReplyMarkup").len(), 1);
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
