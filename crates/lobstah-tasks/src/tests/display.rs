//! Displayed messages: what the use case asks of the notifier, and the dedup of the `Stop` text.

use super::super::*;
use crate::Notifier;
use lobstah_core::channel::Phase;
use lobstah_core::task::Lifecycle;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Calls(Mutex<Vec<(String, String)>>);

struct Rec(Arc<Calls>);

impl Notifier for Rec {
    fn surface_changed(&self, _id: &TaskId, _title: &str, _phase: Phase) {}
    fn reply_completed(&self, _id: &TaskId, text: &str, key: &str) {
        self.0.0.lock().unwrap().push((text.to_owned(), key.to_owned()));
    }
}

fn rig() -> (Mem, Tasks, Arc<Calls>) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let calls = Arc::new(Calls::default());
    let app = two(&mem, &tmux).with_notifier(Arc::new(Rec(Arc::clone(&calls))));
    hook(&app, &mem, "SessionStart", None, None);
    (mem, app, calls)
}

fn show(app: &Tasks, mem: &Mem, text: &str, key: &str) {
    let r = row(mem, 0);
    app.message_displayed((Some(&r.id), None), Some(&r.claude_session_id), text, key).unwrap();
}

fn hook(app: &Tasks, mem: &Mem, name: &str, prompt: Option<&str>, reply: Option<&str>) {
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

fn texts(calls: &Calls) -> Vec<String> {
    calls.0.lock().unwrap().iter().map(|c| c.0.clone()).collect()
}

#[test]
fn blank_text_is_skipped() {
    let (mem, app, calls) = rig();
    show(&app, &mem, "", "k1");
    show(&app, &mem, " \n\t", "k2");
    assert!(texts(&calls).is_empty());
}

#[test]
fn a_stop_with_the_displayed_text_sends_nothing_more() {
    let (mem, app, calls) = rig();
    hook(&app, &mem, "UserPromptSubmit", Some("go"), None);
    show(&app, &mem, "A", "k1");
    show(&app, &mem, "B\n", "k2");
    hook(&app, &mem, "Stop", None, Some("B"));
    assert_eq!(texts(&calls), ["A", "B\n"]);
}

#[test]
fn a_stop_with_no_displayed_text_still_sends_the_reply() {
    let (mem, app, calls) = rig();
    hook(&app, &mem, "UserPromptSubmit", Some("go"), None);
    hook(&app, &mem, "Stop", None, Some("final"));
    assert_eq!(texts(&calls), ["final"]);
}

#[test]
fn a_stop_with_another_text_sends_both() {
    let (mem, app, calls) = rig();
    hook(&app, &mem, "UserPromptSubmit", Some("go"), None);
    show(&app, &mem, "A", "k1");
    hook(&app, &mem, "Stop", None, Some("B"));
    assert_eq!(texts(&calls), ["A", "B"]);
}

#[test]
fn the_mark_does_not_reach_the_next_turn() {
    let (mem, app, calls) = rig();
    hook(&app, &mem, "UserPromptSubmit", Some("one"), None);
    show(&app, &mem, "same", "k1");
    hook(&app, &mem, "Stop", None, Some("same"));
    hook(&app, &mem, "UserPromptSubmit", Some("two"), None);
    hook(&app, &mem, "Stop", None, Some("same"));
    assert_eq!(texts(&calls), ["same", "same"]);
}

#[test]
fn a_done_task_and_a_foreign_session_send_nothing() {
    let (mem, app, calls) = rig();
    let r = row(&mem, 0);
    let other = row(&mem, 1).claude_session_id;
    app.message_displayed((Some(&r.id), None), Some(&other), "x", "k1").unwrap();
    mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done;
    show(&app, &mem, "y", "k2");
    assert!(texts(&calls).is_empty());
}

#[test]
fn a_late_display_of_the_stop_text_is_not_sent_again() {
    let (mem, app, calls) = rig();
    hook(&app, &mem, "UserPromptSubmit", Some("go"), None);
    hook(&app, &mem, "Stop", None, Some("final"));
    show(&app, &mem, "final", "k1");
    assert_eq!(texts(&calls), ["final"]);
}

#[test]
fn a_late_display_of_another_text_is_still_sent() {
    let (mem, app, calls) = rig();
    hook(&app, &mem, "UserPromptSubmit", Some("go"), None);
    hook(&app, &mem, "Stop", None, Some("final"));
    show(&app, &mem, "other", "k1");
    assert_eq!(texts(&calls), ["final", "other"]);
}

#[test]
fn the_reply_mark_does_not_reach_the_next_turn() {
    let (mem, app, calls) = rig();
    hook(&app, &mem, "UserPromptSubmit", Some("one"), None);
    hook(&app, &mem, "Stop", None, Some("final"));
    show(&app, &mem, "final", "k1");
    hook(&app, &mem, "UserPromptSubmit", Some("two"), None);
    show(&app, &mem, "final", "k2");
    assert_eq!(texts(&calls), ["final", "final"]);
}
