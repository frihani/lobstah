use super::*;
use crate::Notifier;
use lobstah_core::channel::Phase;

#[derive(Default)]
struct Calls {
    replies: Mutex<Vec<(String, String)>>,
    failed: Mutex<Vec<String>>,
}

struct Rec(Arc<Calls>);

impl Notifier for Rec {
    fn surface_changed(&self, _id: &TaskId, _title: &str, _phase: Phase) {}
    fn reply_completed(&self, _id: &TaskId, text: &str, key: &str) {
        self.0.replies.lock().unwrap().push((text.to_owned(), key.to_owned()));
    }
    fn turn_failed(&self, _id: &TaskId, key: &str) {
        self.0.failed.lock().unwrap().push(key.to_owned());
    }
}

fn rig() -> (Mem, Tasks, Arc<Calls>) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let calls = Arc::new(Calls::default());
    let app = two(&mem, &tmux).with_notifier(Arc::new(Rec(Arc::clone(&calls))));
    live(&mem, &app);
    (mem, app, calls)
}

/// Sends a hook to task `at`, with the session id of task `session_of`.
fn send_as(app: &Tasks, mem: &Mem, (at, session_of): (usize, usize), name: &str, reply: Option<&str>) {
    let event = HookEvent {
        name: name.to_owned(),
        session_id: Some(row(mem, session_of).claude_session_id),
        prompt: None,
        reply: reply.map(str::to_owned),
        ..HookEvent::default()
    };
    app.hook_event(Some(&row(mem, at).id), None, &event).unwrap();
}

fn send(app: &Tasks, mem: &Mem, name: &str, prompt: Option<&str>, reply: Option<&str>) {
    let r = row(mem, 0);
    let event = HookEvent {
        name: name.to_owned(),
        session_id: Some(r.claude_session_id),
        prompt: prompt.map(str::to_owned),
        reply: reply.map(str::to_owned),
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &event).unwrap();
}

#[test]
fn a_completed_reply_calls_the_notifier_once_with_the_turn_key() {
    let (mem, app, calls) = rig();
    send(&app, &mem, "UserPromptSubmit", Some("Fix it."), None);
    send(&app, &mem, "Stop", None, Some("done"));
    let seen = calls.replies.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "done");
    assert!(seen[0].1.starts_with("reply:"), "{}", seen[0].1);
}

#[test]
fn a_repeated_stop_gets_the_same_key() {
    let (mem, app, calls) = rig();
    send(&app, &mem, "UserPromptSubmit", Some("Fix it."), None);
    send(&app, &mem, "Stop", None, Some("done"));
    send(&app, &mem, "Stop", None, Some("done"));
    let seen = calls.replies.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].1, seen[1].1);
}

#[test]
fn a_new_turn_gets_a_new_key() {
    let (mem, app, calls) = rig();
    for prompt in ["one", "two"] {
        send(&app, &mem, "UserPromptSubmit", Some(prompt), None);
        send(&app, &mem, "Stop", None, Some("same text"));
    }
    let seen = calls.replies.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_ne!(seen[0].1, seen[1].1);
}

#[test]
fn no_text_and_other_events_call_nothing() {
    let (mem, app, calls) = rig();
    send(&app, &mem, "UserPromptSubmit", Some("Fix it."), None);
    for (name, reply) in [("Stop", None), ("Stop", Some(" \n")), ("PreToolUse", Some("x")), ("PostToolUse", Some("x"))]
    {
        send(&app, &mem, name, None, reply);
    }
    assert!(calls.replies.lock().unwrap().is_empty());
    assert!(calls.failed.lock().unwrap().is_empty());
}

#[test]
fn a_stop_failure_sets_error_and_alerts_once() {
    let (mem, app, calls) = rig();
    send(&app, &mem, "UserPromptSubmit", Some("Fix it."), None);
    send(&app, &mem, "StopFailure", None, None);
    send(&app, &mem, "StopFailure", None, None);
    assert_eq!(row(&mem, 0).turn, Turn::Error);
    let failed = calls.failed.lock().unwrap().clone();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].starts_with("error:"), "{}", failed[0]);
}

#[test]
fn two_tasks_with_no_turn_rows_each_get_their_own_alert() {
    let (mem, app, calls) = rig();
    for at in 0..2 {
        mem.rows.lock().unwrap()[at].turn = Turn::Working;
        send_as(&app, &mem, (at, at), "StopFailure", None);
    }
    let failed = calls.failed.lock().unwrap().clone();
    assert_eq!(failed.len(), 2);
    assert_ne!(failed[0], failed[1]);
    assert!(failed.iter().all(|k| k.starts_with("error:") && k.ends_with(":0")), "{failed:?}");
}

#[test]
fn two_tasks_with_the_same_reply_and_no_turn_rows_each_get_the_reply() {
    let (mem, app, calls) = rig();
    for at in 0..2 {
        send_as(&app, &mem, (at, at), "Stop", Some("same text"));
    }
    let seen = calls.replies.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_ne!(seen[0].1, seen[1].1);
}

#[test]
fn a_stop_and_a_stop_failure_from_another_session_change_nothing() {
    let (mem, app, calls) = rig();
    let before = row(&mem, 0).turn;
    send_as(&app, &mem, (0, 1), "Stop", Some("not mine"));
    assert_eq!(row(&mem, 0).turn, before);
    send(&app, &mem, "UserPromptSubmit", Some("Fix it."), None);
    send_as(&app, &mem, (0, 1), "StopFailure", None);
    assert!(calls.replies.lock().unwrap().is_empty());
    assert!(calls.failed.lock().unwrap().is_empty());
    assert_eq!(row(&mem, 0).turn, Turn::Working);
}

#[test]
fn a_stop_failure_cancels_a_pending_delivery() {
    let (mem, app, _calls) = rig();
    send(&app, &mem, "UserPromptSubmit", Some("Fix it."), None);
    assert!(app.schedule(&row(&mem, 0), crate::delayed::Kind::Start));
    send(&app, &mem, "StopFailure", None, None);
    assert_eq!(row(&mem, 0).turn, Turn::Error);
    // A new schedule starts only when none is pending.
    assert!(app.schedule(&row(&mem, 0), crate::delayed::Kind::Stop));
}
