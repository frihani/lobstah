//! Stage 37: plan approval cards (`ExitPlanMode`), against a fake Bot API on loopback.
//! The token, the plan and the secret are made-up. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{FakeBot, Reply, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicI64, Ordering};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::{Duration, Instant};

const TOKEN: &str = "123456:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const EMPTY: &str = r#"{"ok":true,"result":[]}"#;
const ME: &str = r#"{"ok":true,"result":{"id":99,"username":"LobstahBot"}}"#;
const LIMIT: Duration = Duration::from_secs(20);
const TOPIC: i64 = 501;
const ANSWERED: &str = "Already answered.";
const APPROVED: &str = "Plan approved.";
const CHANGE: &str = "Send your changes as the next message.";
const NAME: &str = "t12";
const PATH: &str = "/work/plans/zebra-plan.md";
const ASK: &str = "Claude asks to approve a plan:";
const GENERIC: &str = "Claude asks for permission:";
const GENERIC_ALLOW: &str =
    r#"{"hookSpecificOutput":{"decision":{"behavior":"allow"},"hookEventName":"PermissionRequest"}}"#;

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
    CardsOff,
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
    let sb = common::sandbox(&bin).with_telegram_api_base(&fake.base()).with_telegram_backoff_ms(100);
    let cards = if mode == Mode::CardsOff { "false" } else { "true" };
    let config = format!(
        "telegram:\n  enabled: true\n  poll: true\n  permission_cards: {cards}\n  user_id: 11\n  chat_id: 22\n"
    );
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

fn push(fake: &FakeBot, list: &[Value]) {
    let body = json!({"ok": true, "result": list}).to_string();
    fake.push_front(Reply::new("getUpdates", 200, &body).times(1));
}

fn tap_as(r: &Rig, user: i64, chat: i64, thread: i64, message: i64, data: &str) {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    let m = json!({"message_id": message, "message_thread_id": thread, "is_topic_message": true, "chat": {"id": chat}});
    let q = json!({"id": format!("cq{id}"), "from": {"id": user, "is_bot": false}, "data": data, "message": m});
    push(r.fake, &[json!({"update_id": id, "callback_query": q})]);
}

fn tap(r: &Rig, message: i64, data: &str) {
    tap_as(r, 11, 22, TOPIC, message, data);
}

fn settle() {
    std::thread::sleep(Duration::from_millis(500));
}

fn wait_answers(r: &Rig, n: usize) -> Vec<String> {
    poll("the answers", || (answers(r.fake).len() >= n).then(|| answers(r.fake)))
}

type Hook<'s> = ScopedJoinHandle<'s, (Option<i32>, String)>;

fn cards(fake: &FakeBot, prefix: &str) -> Vec<Value> {
    bodies(fake, "sendMessage").into_iter().filter(|b| b["text"].as_str().unwrap().starts_with(prefix)).collect()
}

fn fake_secret() -> String {
    ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat()
}

fn plan_input(plan: &str) -> Value {
    json!({"plan": plan, "planFilePath": PATH, "allowedPrompts": [{"tool": "Bash", "prompt": "run tests"}]})
}

fn zebra_plan() -> Value {
    plan_input(&format!("Step one: add the zebra cache.\n  Step two: key {}\nStep three: ship walrus", fake_secret()))
}

fn approve_out(input: &Value) -> String {
    let update = json!({"type": "setMode", "mode": "default", "destination": "session"});
    let decision = json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": [update]});
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}}).to_string()
}

fn deny_out() -> String {
    let decision = json!({"behavior": "deny", "message": "Tell Claude what to change in your next message."});
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}}).to_string()
}

/// Runs the real `lobstah hook` for one permission request in a thread. Returns it, the card and its buttons' data.
fn ask<'s, 'e: 's>(
    r: &'s Rig<'e>,
    s: &'s Scope<'s, 'e>,
    message: i64,
    tool: &str,
    input: &Value,
    prefix: &str,
) -> (Hook<'s>, Value, Vec<String>) {
    let before = cards(r.fake, prefix).len();
    let reply = format!(r#"{{"ok":true,"result":{{"message_id":{message}}}}}"#);
    r.fake.push_front(Reply::new("sendMessage", 200, &reply).times(1));
    let payload =
        json!({"hook_event_name": "PermissionRequest", "session_id": r.t.sid, "tool_name": tool, "tool_input": input});
    let name = format!("p{}", HOOKS.fetch_add(1, Ordering::SeqCst));
    let handle = s.spawn(move || r.sb.hook_stdout(&name, &r.t.id, &r.t.runtime_id, &payload).unwrap());
    let card = poll("the card", || cards(r.fake, prefix).get(before).cloned());
    settle();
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

fn plan_card<'s, 'e: 's>(r: &'s Rig<'e>, s: &'s Scope<'s, 'e>, message: i64) -> (Hook<'s>, Value, Vec<String>) {
    ask(r, s, message, "ExitPlanMode", &zebra_plan(), ASK)
}

#[test]
fn a01_the_card_has_two_buttons_the_redacted_plan_and_the_path() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, card, data) = plan_card(r, s, 7101);
            let rows = card["reply_markup"]["inline_keyboard"].as_array().unwrap();
            let labels: Vec<&str> =
                rows.iter().flat_map(|row| row.as_array().unwrap()).map(|b| b["text"].as_str().unwrap()).collect();
            assert_eq!(labels, ["Approve plan", "Tell Claude what to change"]);
            assert!(data[0].starts_with("p:") && data[0].ends_with(":0") && data[1].ends_with(":1"), "{data:?}");
            assert!(!card["disable_notification"].as_bool().unwrap_or(false), "not silent");
            let text = card["text"].as_str().unwrap();
            assert!(text.starts_with(&format!("{ASK}\n{PATH}\nStep one: add the zebra cache.\nStep two:")), "{text}");
            assert!(text.contains("[redacted]") && !text.contains("abcdefghij"), "{text}");
            assert!(text.contains("\nStep three: ship walrus"), "{text}");
            assert_eq!(field(r.sb, &r.t.id, "turn"), "PERMISSION");
            tap(r, 7101, &data[1]);
            finish(hook);
        });
    });
}

#[test]
fn a02_approve_prints_exactly_the_approve_json_and_clears_the_buttons() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = plan_card(r, s, 7102);
            tap(r, 7102, &data[0]);
            let (code, out) = finish(hook);
            assert_eq!(code, Some(0));
            assert_eq!(out.trim(), approve_out(&zebra_plan()));
            assert_eq!(wait_answers(r, 1), [APPROVED]);
            poll("the buttons cleared", || r.fake.calls().iter().any(|c| c.method.starts_with("edit")).then_some(()));
            poll("the turn", || (field(r.sb, &r.t.id, "turn") != "PERMISSION").then_some(()));
        });
    });
}

#[test]
fn a03_tell_claude_what_to_change_prints_the_deny_json() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = plan_card(r, s, 7103);
            tap(r, 7103, &data[1]);
            let (code, out) = finish(hook);
            assert_eq!((code, out.trim()), (Some(0), deny_out().as_str()));
            assert_eq!(wait_answers(r, 1), [CHANGE]);
        });
    });
}

#[test]
fn a04_a_second_tap_is_already_answered_and_the_output_stays() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = plan_card(r, s, 7104);
            tap(r, 7104, &data[0]);
            let (_, first) = finish(hook);
            wait_answers(r, 1);
            tap(r, 7104, &data[1]);
            tap(r, 7104, &data[0]);
            assert_eq!(wait_answers(r, 3), [APPROVED, ANSWERED, ANSWERED]);
            assert_eq!(first.trim(), approve_out(&zebra_plan()));
        });
    });
}

#[test]
fn a05_forged_taps_resolve_nothing_then_a_real_tap_works() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = plan_card(r, s, 7105);
            tap(r, 7105, "p:99999:0");
            tap_as(r, 11, 22, TOPIC + 1, 7105, &data[0]);
            tap(r, 7106, &data[0]);
            tap(r, 7105, &data[0].replacen("p:", "q:", 1));
            assert_eq!(wait_answers(r, 4), [ANSWERED; 4]);
            settle();
            assert!(!hook.is_finished(), "the hook still waits");
            tap(r, 7105, &data[0]);
            assert_eq!(finish(hook).1.trim(), approve_out(&zebra_plan()));
        });
    });
}

#[test]
fn a06_a_foreign_user_or_chat_gets_no_answer() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (hook, _card, data) = plan_card(r, s, 7106);
            tap_as(r, 12, 22, TOPIC, 7106, &data[0]);
            tap_as(r, 11, 23, TOPIC, 7106, &data[0]);
            settle();
            assert!(answers(r.fake).is_empty() && !hook.is_finished());
            tap(r, 7106, &data[1]);
            assert_eq!(finish(hook).1.trim(), deny_out());
        });
    });
}

#[test]
fn a07_the_switch_off_gives_no_decision_and_no_card() {
    rig_with(Mode::CardsOff, |r| {
        let payload = json!({"hook_event_name": "PermissionRequest", "session_id": r.t.sid, "tool_name": "ExitPlanMode", "tool_input": zebra_plan()});
        let out = r.sb.hook_stdout("off", &r.t.id, &r.t.runtime_id, &payload).unwrap();
        assert_eq!((out.0, out.1.as_str()), (Some(0), ""));
        settle();
        assert!(bodies(r.fake, "sendMessage").is_empty());
        assert_ne!(field(r.sb, &r.t.id, "turn"), "PERMISSION");
    });
}

#[test]
fn a08_a_generic_request_keeps_its_card_and_its_plain_allow() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let (plan_hook, _c, plan_data) = plan_card(r, s, 7108);
            let (hook, card, data) = ask(r, s, 7208, "Bash", &json!({"command": "ls -la"}), GENERIC);
            assert_eq!(card["text"], format!("{GENERIC}\nBash: ls -la"));
            tap(r, 7208, &plan_data[0]);
            tap(r, 7108, &data[1]);
            assert_eq!(wait_answers(r, 2), [ANSWERED; 2]);
            tap(r, 7208, &data[0]);
            let (_, out) = finish(hook);
            assert_eq!(out.trim(), GENERIC_ALLOW);
            assert!(!out.contains("updatedInput") && !out.contains("updatedPermissions"));
            assert!(!plan_hook.is_finished());
            tap(r, 7108, &plan_data[1]);
            assert_eq!(finish(plan_hook).1.trim(), deny_out());
        });
    });
}

#[test]
fn a09_a_long_plan_is_cut_to_one_message_with_the_fixed_last_line() {
    rig_with(Mode::Normal, |r| {
        std::thread::scope(|s| {
            let long = (0..300).map(|n| format!("Line {n} {}", "x".repeat(90))).collect::<Vec<_>>().join("\n");
            let (hook, card, data) = ask(r, s, 7109, "ExitPlanMode", &plan_input(&long), ASK);
            let text = card["text"].as_str().unwrap();
            assert!(text.ends_with("\n(plan cut)") && text.chars().count() < 3500, "{}", text.len());
            assert_eq!(cards(r.fake, ASK).len(), 1);
            tap(r, 7109, &data[0]);
            assert_eq!(finish(hook).1.trim(), approve_out(&plan_input(&long)));
        });
    });
}
