//! Stage 44: the `/recover` command against a fake Bot API on loopback, with a made-up token and texts.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.
#![expect(clippy::unwrap_used, reason = "tests may unwrap")]
mod common;
use lobstah_e2e::{Daemon, FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(25);
const NONE_LINE: &str = "Nothing needs recovery.";
const CARD_TEXT: &str = "This task was interrupted while Claude was working.";
const NOT_NEEDED: &str = "This task does not need recovery.";
const STALE: &str = "This task no longer needs recovery.";
const HANDLED: &str = "Already handled";
const SECRET: &str = "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6";
static NEXT: AtomicI64 = AtomicI64::new(100);

struct Task {
    id: String,
    runtime: String,
    short: String,
    sid: String,
    tmux: String,
    thread: i64,
}

struct Rig<'a> {
    fake: &'a FakeBot,
    sb: &'a Sandbox,
}

/// A daemon with `n` live tasks, topics 501 and up. The body gets the first daemon, to stop it when it needs a restart.
fn rig(n: usize, body: impl FnOnce(&Rig, &Daemon, &[Task])) {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let mut script = Vec::new(); // no-mut: the replies are pushed below
    for k in 0..n {
        let b = format!(r#"{{"ok":true,"result":{{"message_thread_id":{}}}}}"#, 501 + k);
        script.push(Reply::new("createForumTopic", 200, &b).times(1));
    }
    script.push(Reply::new("getMe", 200, ME));
    script.push(Reply::new("getUpdates", 200, EMPTY).held(300));
    let fake = FakeBot::start(script).unwrap();
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let config = "telegram:\n  enabled: true\n  poll: true\n  user_id: 11\n  chat_id: 22\n";
    std::fs::write(sb.root().join("c").join("config.yaml"), config).unwrap();
    let token = sb.root().join("c").join("token");
    std::fs::write(&token, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o600)).unwrap();
    sb.install_recording_claude().unwrap();
    let d = common::started(&sb);
    let tasks: Vec<Task> = (0..n).map(|k| started(&sb, &fake, k)).collect();
    body(&Rig { fake: &fake, sb: &sb }, &d, &tasks);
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

fn view(sb: &Sandbox, id: &str) -> Value {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    r["tasks"].as_array().unwrap().iter().find(|t| t["id"] == id).cloned().unwrap()
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    view(sb, id)[k].as_str().unwrap_or_default().to_owned()
}

fn hook(sb: &Sandbox, id: &str, runtime: &str, payload: &Value) {
    assert_eq!(sb.hook(id, runtime, payload).unwrap(), Some(0));
}

fn started(sb: &Sandbox, fake: &FakeBot, k: usize) -> Task {
    let cwd = sb.root().join("w").join(format!("t19-{k}"));
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let at = sb.rpc("task.attach", &json!({"selector": id})).unwrap();
    let runtime = at["runtime_id"].as_str().unwrap().to_owned();
    let v = poll("the session id", || Some(view(sb, &id)).filter(|v| v["claude_session_id"].is_string()));
    let sid = v["claude_session_id"].as_str().unwrap().to_owned();
    poll("the fake claude", || launches(sb).len().ge(&(k + 1)).then_some(()));
    hook(sb, &id, &runtime, &json!({"hook_event_name": "SessionStart", "session_id": sid, "source": "startup"}));
    poll("LIVE", || (field(sb, &id, "runtime") == "LIVE").then_some(()));
    poll("the topic", || (count(fake, "createForumTopic") > k).then_some(()));
    let short = v["short_id"].as_str().unwrap().to_owned();
    let tmux = v["tmux_session"].as_str().unwrap().to_owned();
    Task { id, runtime, short, sid, tmux, thread: 501 + i64::try_from(k).unwrap() }
}

fn launches(sb: &Sandbox) -> Vec<Vec<String>> {
    let text = std::fs::read_to_string(sb.root().join("claude-argv.log")).unwrap_or_default();
    let blocks: Vec<&str> = text.split("---\n").collect();
    let done = blocks.len().saturating_sub(1);
    blocks.iter().take(done).map(|b| b.lines().map(str::to_owned).collect()).collect()
}

/// The tasks are cut off mid-turn and found INTERRUPTED after a restart. Returns the new daemon.
fn interrupt<'a>(r: &Rig<'a>, d: &Daemon, tasks: &[Task]) -> Daemon<'a> {
    for t in tasks {
        let p = json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": "hi"});
        hook(r.sb, &t.id, &t.runtime, &p);
        poll("WORKING", || (field(r.sb, &t.id, "turn") == "WORKING").then_some(()));
    }
    d.stop().unwrap();
    for t in tasks {
        assert_eq!(r.sb.tmux(&["kill-session", "-t", &t.tmux]).unwrap().status, Some(0));
    }
    let again = common::started(r.sb);
    for t in tasks {
        poll("INTERRUPTED_WORK", || (field(r.sb, &t.id, "recovery") == "INTERRUPTED_WORK").then_some(()));
    }
    wait_text(r.fake, "Lobstah recovered after a restart");
    again
}

fn calls_of(fake: &FakeBot, method: &str) -> Vec<Value> {
    fake.calls().iter().filter(|c| c.method == method).map(|c| serde_json::from_str(&c.body).unwrap()).collect()
}

fn count(fake: &FakeBot, method: &str) -> usize {
    calls_of(fake, method).len()
}

fn texts(fake: &FakeBot) -> Vec<String> {
    calls_of(fake, "sendMessage").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}
fn answers(fake: &FakeBot) -> Vec<String> {
    calls_of(fake, "answerCallbackQuery").iter().map(|b| b["text"].as_str().unwrap().to_owned()).collect()
}

fn wait_text(fake: &FakeBot, want: &str) -> String {
    poll(want, || texts(fake).into_iter().find(|t| t.contains(want)))
}

fn wait_answers(fake: &FakeBot, n: usize) -> Vec<String> {
    poll("the answers", || Some(answers(fake)).filter(|a| a.len() >= n))
}

fn push(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

/// Sends a command text from user 11 in `thread`, or in General when `thread` is `None`.
fn send(fake: &FakeBot, thread: Option<i64>, text: &str) {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    // no-mut: the thread fields are added below
    let mut m = json!({"message_id": id, "text": text, "from": {"id": 11, "is_bot": false}, "chat": {"id": 22}});
    if let Some(t) = thread {
        m["message_thread_id"] = json!(t);
        m["is_topic_message"] = json!(true);
    }
    push(fake, &[json!({"update_id": id, "message": m})]);
}

fn tap_update(user: i64, thread: i64, message: i64, data: &str) -> Value {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": message, "message_thread_id": thread, "is_topic_message": true, "chat": {"id": 22}});
    let q = json!({"id": format!("cq{id}"), "from": {"id": user, "is_bot": false}, "data": data, "message": m});
    json!({"update_id": id, "callback_query": q})
}

/// Sends `/recover` into the task topic and returns the card buttons as (label, data). The fake gives the card `message`.
fn offer(r: &Rig, t: &Task, message: i64) -> Vec<(String, String)> {
    let before = calls_of(r.fake, "sendMessage").iter().filter(|b| b["text"] == CARD_TEXT).count();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    send(r.fake, Some(t.thread), "/recover");
    let card = poll("the card", || {
        let cards: Vec<Value> =
            calls_of(r.fake, "sendMessage").into_iter().filter(|b| b["text"] == CARD_TEXT).collect();
        let rows = cards.get(before)?["reply_markup"]["inline_keyboard"].as_array()?;
        let flat = rows.iter().flat_map(|row| row.as_array().unwrap().iter());
        Some(
            flat.map(|b| (b["text"].as_str().unwrap().to_owned(), b["callback_data"].as_str().unwrap().to_owned()))
                .collect(),
        )
    });
    // The send thread stores the message id, then sends the next row: a later General reply proves the id is stored.
    send(r.fake, None, "/help");
    wait_text(r.fake, "/new <prompt>, /recover, /help.");
    card
}

fn tap(r: &Rig, t: &Task, message: i64, data: &str) {
    push(r.fake, &[tap_update(11, t.thread, message, data)]);
}

fn assert_resumes(sb: &Sandbox, sid: &str) {
    let all = poll("the resumed launch", || Some(launches(sb)).filter(|l| l.len() >= 2));
    let l = &all[1];
    assert!(l.iter().any(|w| w == "--resume") && l.iter().any(|w| w == sid), "{l:?}");
    assert!(!l.iter().any(|w| w == "--continue" || w == "--session-id"), "{l:?}");
}

fn assert_no_more_launches(sb: &Sandbox, n: usize) {
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(launches(sb).len(), n, "{:?}", launches(sb));
}

fn cleared(r: &Rig, message: i64) {
    poll("the buttons removed", || {
        calls_of(r.fake, "editMessageReplyMarkup").iter().any(|b| b["message_id"] == message).then_some(())
    });
}

#[test]
fn r1_recover_in_general_with_nothing_to_recover_says_so() {
    rig(1, |r, _d, _t| {
        send(r.fake, None, "/recover");
        wait_text(r.fake, NONE_LINE);
        assert_eq!(texts(r.fake).iter().filter(|t| t.contains("need recovery")).count(), 0);
    });
}

#[test]
fn r2_recover_in_general_lists_both_tasks_with_a_redacted_title() {
    rig(2, |r, d, t| {
        r.sb.rpc("task.rename", &json!({"selector": t[0].id, "title": "alpha job"})).unwrap();
        r.sb.rpc("task.rename", &json!({"selector": t[1].id, "title": format!("beta {SECRET}")})).unwrap();
        let _again = interrupt(r, d, t);
        send(r.fake, None, "/recover");
        let text = poll("the list", || texts(r.fake).into_iter().find(|t| t.starts_with("2 task(s) need")));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert!(lines[1].starts_with(&format!("{}  alpha job", t[0].short)), "{text}");
        assert!(lines[2].starts_with(&format!("{}  beta ", t[1].short)), "{text}");
        assert!(!text.contains(SECRET) && !text.contains("ghp_aB3"), "{text}");
        assert_eq!(lines[3], "Open a task's topic and send /recover to review it.");
    });
}

#[test]
fn r3_recover_in_a_topic_shows_a_card_with_three_buttons() {
    rig(1, |r, d, t| {
        let _again = interrupt(r, d, t);
        let card = offer(r, &t[0], 7001);
        let labels: Vec<&str> = card.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["Recover & Continue", "Leave Paused", "Mark Done"]);
        let datas: Vec<&str> = card.iter().map(|(_, d)| d.as_str()).collect();
        let id = datas[0].split(':').nth(1).unwrap();
        assert_eq!(datas, [format!("c:{id}:0"), format!("c:{id}:1"), format!("c:{id}:2")]);
        assert!(datas.iter().all(|d| d.len() <= 64));
        assert_eq!(field(r.sb, &t[0].id, "recovery"), "INTERRUPTED_WORK");
    });
}

#[test]
fn r4_tap_recover_resumes_the_stored_session_and_removes_the_buttons() {
    rig(1, |r, d, t| {
        let _again = interrupt(r, d, t);
        let card = offer(r, &t[0], 7001);
        tap(r, &t[0], 7001, &card[0].1);
        assert_eq!(wait_answers(r.fake, 1), ["Recovering."]);
        assert_resumes(r.sb, &t[0].sid);
        poll("STARTING", || (field(r.sb, &t[0].id, "runtime") == "STARTING").then_some(()));
        assert_eq!(field(r.sb, &t[0].id, "recovery"), "RECOVERING");
        assert_eq!(field(r.sb, &t[0].id, "lifecycle"), "OPEN");
        cleared(r, 7001);
        wait_text(r.fake, "Recovering. Claude resumes the same session.");
    });
}

#[test]
fn r5_tap_leave_paused_changes_nothing_and_removes_the_buttons() {
    rig(1, |r, d, t| {
        let _again = interrupt(r, d, t);
        let card = offer(r, &t[0], 7001);
        tap(r, &t[0], 7001, &card[1].1);
        assert_eq!(wait_answers(r.fake, 1), ["Left paused."]);
        cleared(r, 7001);
        wait_text(r.fake, "Left paused. Nothing changed.");
        assert_eq!(field(r.sb, &t[0].id, "recovery"), "INTERRUPTED_WORK");
        assert_eq!(field(r.sb, &t[0].id, "lifecycle"), "OPEN");
        assert_no_more_launches(r.sb, 1);
    });
}

#[test]
fn r6_tap_mark_done_completes_the_task_and_removes_the_buttons() {
    rig(1, |r, d, t| {
        let _again = interrupt(r, d, t);
        let card = offer(r, &t[0], 7001);
        tap(r, &t[0], 7001, &card[2].1);
        assert_eq!(wait_answers(r.fake, 1), ["Done."]);
        poll("DONE", || (field(r.sb, &t[0].id, "lifecycle") == "DONE").then_some(()));
        cleared(r, 7001);
        wait_text(r.fake, "Task marked done.");
        assert_no_more_launches(r.sb, 1);
    });
}

#[test]
fn r7_a_second_tap_on_the_same_card_recovers_nothing_more() {
    rig(1, |r, d, t| {
        let _again = interrupt(r, d, t);
        let card = offer(r, &t[0], 7001);
        tap(r, &t[0], 7001, &card[0].1);
        wait_answers(r.fake, 1);
        assert_resumes(r.sb, &t[0].sid);
        tap(r, &t[0], 7001, &card[0].1);
        assert_eq!(wait_answers(r.fake, 2)[1], HANDLED);
        assert_no_more_launches(r.sb, 2);
    });
}

#[test]
fn r8_a_tap_from_a_user_off_the_allowlist_does_nothing() {
    rig(1, |r, d, t| {
        let _again = interrupt(r, d, t);
        let card = offer(r, &t[0], 7001);
        push(r.fake, &[tap_update(77, t[0].thread, 7001, &card[0].1)]);
        std::thread::sleep(Duration::from_millis(2000));
        assert_eq!(answers(r.fake).len(), 0);
        assert_eq!(count(r.fake, "editMessageReplyMarkup"), 0);
        assert_eq!(field(r.sb, &t[0].id, "recovery"), "INTERRUPTED_WORK");
        assert_no_more_launches(r.sb, 1);
        tap(r, &t[0], 7001, &card[0].1);
        assert_eq!(wait_answers(r.fake, 1), ["Recovering."]);
        assert_resumes(r.sb, &t[0].sid);
    });
}

#[test]
fn r9_recover_in_the_topic_of_a_live_task_gets_the_plain_line_and_no_card() {
    rig(1, |r, _d, t| {
        send(r.fake, Some(t[0].thread), "/recover");
        wait_text(r.fake, NOT_NEEDED);
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(texts(r.fake).iter().filter(|x| *x == CARD_TEXT).count(), 0);
        assert_eq!(field(r.sb, &t[0].id, "runtime"), "LIVE");
    });
}

#[test]
fn r10_a_card_for_a_task_the_cli_already_recovered_does_nothing() {
    rig(1, |r, d, t| {
        let _again = interrupt(r, d, t);
        let card = offer(r, &t[0], 7001);
        let o = r.sb.cli(&["recover", &t[0].id, "--yes"]).unwrap();
        assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
        assert_resumes(r.sb, &t[0].sid);
        tap(r, &t[0], 7001, &card[0].1);
        assert_eq!(wait_answers(r.fake, 1), [STALE]);
        cleared(r, 7001);
        wait_text(r.fake, "This task no longer needs recovery. Nothing changed.");
        assert_no_more_launches(r.sb, 2);
        assert_eq!(field(r.sb, &t[0].id, "lifecycle"), "OPEN");
    });
}

#[test]
fn r11_the_menu_sent_at_start_holds_recover() {
    rig(0, |r, _d, _t| {
        poll("the menu", || (count(r.fake, "setMyCommands") >= 2).then_some(()));
        for b in calls_of(r.fake, "setMyCommands") {
            let names: Vec<&str> =
                b["commands"].as_array().unwrap().iter().map(|c| c["command"].as_str().unwrap()).collect();
            assert!(names.contains(&"recover"), "{names:?}");
            let item = b["commands"].as_array().unwrap().iter().find(|c| c["command"] == "recover").unwrap();
            assert_eq!(item["description"], "Review interrupted work");
        }
    });
}

#[test]
fn r12_a_run_menu_cancels_the_recover_card_and_a_tap_on_the_old_card_does_nothing() {
    rig(1, |r, d, t| {
        let t = &t[0];
        let stop = json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "Run.\n```sh\n! echo hi\n```\n"});
        hook(r.sb, &t.id, &t.runtime, &stop);
        let _again = interrupt(r, d, std::slice::from_ref(t));
        let card = offer(r, t, 7001);
        send(r.fake, Some(t.thread), "/run");
        cleared(r, 7001);
        tap(r, t, 7001, &card[0].1);
        assert_eq!(wait_answers(r.fake, 1), [HANDLED]);
        assert_no_more_launches(r.sb, 1);
        assert_eq!(field(r.sb, &t.id, "recovery"), "INTERRUPTED_WORK");
        assert_eq!(field(r.sb, &t.id, "runtime"), "INTERRUPTED");
    });
}
