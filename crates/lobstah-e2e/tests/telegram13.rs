//! Stage 38: the reminder nudge and the finished-topic sweep, against a fake Bot API on loopback.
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
const LIMIT: Duration = Duration::from_secs(20);
const WORD: &str = "zebrafinch7q";
const PAST: &str = "2001-01-01T00:00:00Z";
const SECRET_BODY: &str = "abcdef0123456789abcdef";

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

fn topic(thread: i64) -> Reply {
    Reply::new("createForumTopic", 200, &format!(r#"{{"ok":true,"result":{{"message_thread_id":{thread}}}}}"#)).times(1)
}

fn base_script(topics: &[i64], extra: Vec<Reply>) -> Vec<Reply> {
    let mut script = extra; // no-mut: the fixed replies follow the extra ones
    script.extend(topics.iter().map(|t| topic(*t)));
    script.push(Reply::new("editForumTopic", 200, TRUE));
    script.push(Reply::new("closeForumTopic", 200, TRUE));
    script.push(Reply::new("getMe", 200, ME));
    script.push(Reply::new("getUpdates", 200, EMPTY).held(300));
    script
}

fn rig(script: Vec<Reply>, extra_config: &str, body: impl FnOnce(&Sandbox, &FakeBot)) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let config = format!("telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n{extra_config}");
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    body(&sb, &fake);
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

fn started(sb: &Sandbox, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let t = Task { id, runtime_id: at["runtime_id"].as_str().unwrap().to_owned(), sid };
    poll("the fake claude", || {
        let log = std::fs::read_to_string(sb.root().join("claude-argv.log")).unwrap_or_default();
        (log.matches("---").count() >= 1).then_some(())
    });
    hook(sb, &t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    t
}

fn count(fake: &FakeBot, method: &str) -> usize {
    fake.calls().iter().filter(|c| c.method == method).count()
}

fn bodies(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn nudges(fake: &FakeBot) -> Vec<String> {
    let sent = bodies(fake, "sendMessage");
    let all = sent.iter().map(|b| b["text"].as_str().unwrap_or_default().to_owned());
    all.filter(|t| t.contains("is due but")).collect()
}

fn closed_threads(fake: &FakeBot) -> Vec<i64> {
    bodies(fake, "closeForumTopic").iter().map(|b| b["message_thread_id"].as_i64().unwrap()).collect()
}

fn remind(sb: &Sandbox, t: &Task, text: &str) {
    sb.rpc("reminder.create", &json!({"selector": t.id, "prompt": text, "due_at": PAST})).unwrap();
}

fn maintain(sb: &Sandbox, phase: &str) -> String {
    let o = sb.cli(&["maintain", "--phase", phase]).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    o.stdout
}

fn complete(sb: &Sandbox, t: &Task) {
    sb.rpc("task.complete", &json!({"selector": t.id, "force": true})).unwrap();
}

fn wait_topic(fake: &FakeBot, n: usize) {
    poll("a topic", || (count(fake, "createForumTopic") >= n).then_some(()));
}

/// The text of every file in the sandbox root whose name starts with `daemon`.
fn daemon_logs(sb: &Sandbox) -> Vec<String> {
    let files = std::fs::read_dir(sb.root()).unwrap().flatten();
    let named = files.filter(|e| e.file_name().to_string_lossy().starts_with("daemon"));
    named.map(|e| std::fs::read_to_string(e.path()).unwrap_or_default()).collect()
}

fn secret() -> String {
    format!("{}{SECRET_BODY}", concat!("Bear", "er "))
}

#[test]
fn n1_s4_a_due_reminder_on_a_task_that_needs_recovery_sends_one_nudge_and_leaks_nothing() {
    // One failed poll makes the daemon write a log line, so the log scan has text to check.
    let script = base_script(&[501], vec![Reply::new("getUpdates", 500, FAIL).times(1)]);
    rig(script, "", |sb, fake| {
        let d = common::started(sb);
        let t = started(sb, "n1");
        wait_topic(fake, 1);
        hook(sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "start"}));
        poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
        let session = field(sb, &t.id, "tmux_session");
        d.stop().unwrap();
        assert_eq!(sb.tmux(&["kill-session", "-t", &session]).unwrap().status, Some(0));
        let _again = common::started(sb);
        poll("INTERRUPTED_WORK", || (field(sb, &t.id, "recovery") == "INTERRUPTED_WORK").then_some(()));
        remind(sb, &t, &format!("{WORD} {}", secret()));
        maintain(sb, "reminders");
        let sent = poll("the nudge", || Some(nudges(fake)).filter(|n| !n.is_empty()));
        assert_eq!(sent.len(), 1, "{sent:?}");
        let text = &sent[0];
        assert!(text.contains("[redacted]") && !text.contains("abcdef0123"), "{text}");
        assert!(text.contains("needs recovery before it can be delivered"), "{text}");
        maintain(sb, "reminders");
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(nudges(fake).len(), 1);
        let texts = poll("a daemon log", || Some(daemon_logs(sb)).filter(|t| t.iter().any(|x| !x.is_empty())));
        assert!(texts.iter().all(|t| !t.contains(WORD) && !t.contains(SECRET_BODY)));
    });
}

#[test]
fn n2_a_task_with_no_topic_gets_no_nudge_and_the_next_run_retries() {
    let fail = Reply::new("createForumTopic", 500, FAIL).times(6);
    // Six failures at a 100 ms base wait about 6.3 s, so no topic exists before the first run.
    rig(base_script(&[501], vec![fail]), "", |sb, fake| {
        let _d = common::started(sb);
        let t = started(sb, "n2");
        hook(sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "start"}));
        hook(sb, &t, &json!({"hook_event_name": "StopFailure", "session_id": t.sid}));
        poll("ERROR", || (field(sb, &t.id, "turn") == "ERROR").then_some(()));
        remind(sb, &t, "no topic yet");
        assert!(count(fake, "createForumTopic") < 7, "the topic exists already");
        maintain(sb, "reminders");
        std::thread::sleep(Duration::from_millis(600));
        assert!(nudges(fake).is_empty());
        assert!(count(fake, "createForumTopic") < 7, "the topic exists already");
        wait_topic(fake, 7);
        std::thread::sleep(Duration::from_millis(600));
        maintain(sb, "reminders");
        let sent = poll("the nudge after the topic exists", || Some(nudges(fake)).filter(|n| !n.is_empty()));
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].contains("failed, so nothing was delivered"), "{}", sent[0]);
    });
}

/// Three tasks with topics 501 to 503. The first finishes, the clock passes the 4 s window, then the second finishes.
fn three(sb: &Sandbox, fake: &FakeBot) -> [Task; 3] {
    let a = started(sb, "a");
    wait_topic(fake, 1);
    let b = started(sb, "b");
    wait_topic(fake, 2);
    let c = started(sb, "c");
    wait_topic(fake, 3);
    complete(sb, &a);
    std::thread::sleep(Duration::from_millis(5100));
    complete(sb, &b);
    [a, b, c]
}

#[test]
fn s1_the_sweep_closes_only_the_topic_of_a_task_past_the_window_and_never_deletes() {
    let script = base_script(&[501, 502, 503], vec![]);
    rig(script, "  close_finished_topics_after: 4s\n", |sb, fake| {
        let _d = common::started(sb);
        let _tasks = three(sb, fake);
        let out = maintain(sb, "topics");
        assert!(out.contains("1 topic close(s) queued"), "{out}");
        poll("the close", || (count(fake, "closeForumTopic") >= 1).then_some(()));
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(closed_threads(fake), [501]);
        assert_eq!(count(fake, "deleteForumTopic"), 0);
    });
}

#[test]
fn s2_a_failed_close_is_called_again_and_a_closed_topic_is_not_called_a_third_time() {
    let fail = Reply::new("closeForumTopic", 500, FAIL).times(1);
    rig(base_script(&[501, 502, 503], vec![fail]), "  close_finished_topics_after: 4s\n", |sb, fake| {
        let _d = common::started(sb);
        let _tasks = three(sb, fake);
        maintain(sb, "topics");
        poll("the first close call", || (count(fake, "closeForumTopic") >= 1).then_some(()));
        // A run while the failed close is still queued adds no second row, so each run is safe.
        poll("the second close call", || {
            maintain(sb, "topics");
            (count(fake, "closeForumTopic") >= 2).then_some(())
        });
        std::thread::sleep(Duration::from_millis(1000));
        let third = maintain(sb, "topics");
        std::thread::sleep(Duration::from_millis(1000));
        assert!(third.contains("0 topic close(s) queued"), "{third}");
        assert_eq!(count(fake, "closeForumTopic"), 2);
        assert_eq!(closed_threads(fake), [501, 501]);
    });
}

#[test]
fn s3_a_window_of_zero_turns_the_sweep_off() {
    let script = base_script(&[501, 502, 503], vec![]);
    rig(script, "  close_finished_topics_after: 0\n", |sb, fake| {
        let _d = common::started(sb);
        let _tasks = three(sb, fake);
        let out = maintain(sb, "topics");
        assert!(out.contains("0 topic close(s) queued"), "{out}");
        std::thread::sleep(Duration::from_millis(1000));
        assert_eq!(count(fake, "closeForumTopic"), 0);
    });
}
