use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const SECRET: &str = "LEAKSECRET42";
const ACK: &str = "\u{1f99e} Ok";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const LIMIT: Duration = Duration::from_secs(20);
const NO_TASK: &str = "This topic has no task.";
const UNSUPPORTED: &str = "Lobstah reads text messages only for now.";
const QUEUED: &str = "Claude is busy. Your message is queued.";
const CONTROL: &str = "That message has characters Lobstah cannot send to Claude. Nothing was sent.";

macro_rules! rig {
    ($fake:ident, $sb:ident, $d:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let topic = |n: i64| format!(r#"{{"ok":true,"result":{{"message_thread_id":{n}}}}}"#);
        let $fake = FakeBot::start(vec![
            Reply::new("createForumTopic", 200, &topic(501)).times(1),
            Reply::new("createForumTopic", 200, &topic(502)).times(1),
            Reply::new("getUpdates", 200, EMPTY).held(300),
        ])
        .unwrap();
        let $sb = common::sandbox(&bin).with_telegram_api_base(&$fake.base()).with_telegram_backoff_ms(100);
        let ws = $sb.root().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let config = format!(
            "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\nworkspace:\n  tasks: {}\n",
            ws.display()
        );
        std::fs::write($sb.root().join("c").join("config.yaml"), config).unwrap();
        let token = $sb.root().join("c").join("token");
        std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
        let _argv = $sb.install_recording_claude().unwrap();
        let $d = common::started(&$sb);
        $body
    }};
}

struct Task {
    id: String,
    name: String,
    runtime_id: String,
    sid: String,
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

fn wait_fake(sb: &Sandbox) {
    poll("the fake claude", || {
        std::fs::read_to_string(sb.root().join("claude-argv.log")).is_ok_and(|l| l.contains("---")).then_some(())
    });
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

fn session_start(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
}

/// The `SessionStart` hook alone. The pane must still be empty when it returns: the paste waits for the settle time.
fn session_start_hook(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "source": "startup"}));
}

fn stop(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "done"}));
}

fn describe(sb: &Sandbox, id: &str, name: &str) -> Task {
    let sid = poll("the session id", || view(sb, id)?["claude_session_id"].as_str().map(str::to_owned));
    // The attach of a task that has a session hands back its runtime id and changes nothing.
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    Task { id: id.to_owned(), name: name.to_owned(), runtime_id: at["runtime_id"].as_str().unwrap().to_owned(), sid }
}

/// A desktop task with a topic (thread 501 or 502) and a live fake claude. Its turn is waiting.
fn started(sb: &Sandbox, fake: &FakeBot, name: &str, topics: usize) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let t = describe(sb, r["task_id"].as_str().unwrap(), name);
    poll("the topic", || (of(fake, "createForumTopic").len() >= topics).then_some(()));
    wait_fake(sb);
    session_start(sb, &t);
    t
}

fn of(fake: &FakeBot, method: &str) -> Vec<lobstah_e2e::Call> {
    fake.calls().into_iter().filter(|c| c.method == method).collect()
}

/// Every `sendMessage` as (thread, text, silent).
fn sent(fake: &FakeBot) -> Vec<(i64, String, bool)> {
    of(fake, "sendMessage")
        .iter()
        .map(|c| {
            let b: Value = serde_json::from_str(&c.body).unwrap();
            (
                b["message_thread_id"].as_i64().unwrap_or(0), // 0: no thread id (General)
                b["text"].as_str().unwrap().to_owned(),
                b["disable_notification"].as_bool().unwrap(),
            )
        })
        .collect()
}

fn count(fake: &FakeBot, thread: i64, text: &str) -> usize {
    sent(fake).iter().filter(|(t, x, _)| *t == thread && x == text).count()
}

fn wait_text(fake: &FakeBot, thread: i64, text: &str) {
    poll(text, || (count(fake, thread, text) > 0).then_some(()));
}

fn updates(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn text_in(id: i64, thread: Option<i64>, text: &str) -> Value {
    let mut m = json!({"message_id": id, "text": text, "from": {"id": 11, "is_bot": false}, "chat": {"id": 22}}); // no-mut: the thread keys are added below
    if let Some(t) = thread {
        m["message_thread_id"] = json!(t);
        m["is_topic_message"] = json!(true);
    }
    json!({"update_id": id, "message": m})
}

fn pasted(text: &str) -> Vec<u8> {
    format!("\u{1b}[200~{text}\u{1b}[201~\n").into_bytes()
}

fn pane(sb: &Sandbox, t: &Task) -> String {
    String::from_utf8_lossy(&sb.pane_input(&t.name)).into_owned()
}

fn wait_pane(sb: &Sandbox, t: &Task, text: &str) {
    let want = pasted(text);
    poll("the paste", || (sb.pane_input(&t.name).len() >= want.len()).then_some(()));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(pane(sb, t), String::from_utf8_lossy(&want));
}

fn log(sb: &Sandbox) -> String {
    let mut text = String::new(); // no-mut: filled per file
    for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with("daemon") && n.ends_with(".err") {
            text.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    text
}

/// The SQLite files and their sidecars, and the pane record files, hold the secret by design.
fn is_sqlite_or_pane_record(p: &Path) -> bool {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    ["state.db", "search.db"].iter().any(|db| name == *db || name == format!("{db}-wal") || name == format!("{db}-shm"))
        || (name.starts_with("claude-input-") && name.ends_with(".log"))
}

fn leaks(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new(); // no-mut: filled in the loop
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let kind = std::fs::symlink_metadata(&p).unwrap().file_type();
        if kind.is_dir() {
            found.extend(leaks(&p, needle));
        } else if kind.is_file()
            && !is_sqlite_or_pane_record(&p)
            && std::fs::read(&p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
        {
            found.push(p);
        }
    }
    found
}
