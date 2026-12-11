//! The presence decision of `permission_open`: the flag is a plain value, the notifier says what to do.

use super::super::*;
use crate::Notifier;
use lobstah_core::channel::Phase;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Rec {
    terminal: Mutex<usize>,
    cards: Mutex<usize>,
    notes: Mutex<usize>,
    asks: Mutex<usize>,
    plan_notes: Mutex<usize>,
    plan_cards: Mutex<usize>,
    window: i64,
}

impl Notifier for Rec {
    fn surface_changed(&self, _: &TaskId, _: &str, _: Phase) {}
    fn presence_window_s(&self) -> i64 {
        self.window
    }
    fn permission_at_terminal(&self, _: &TaskId, _: &str, _: &str, _: &str) {
        *self.terminal.lock().unwrap() += 1;
    }
    fn permission_requested(&self, _: &TaskId, _: &str, _: &str, _: &str) -> Option<crate::Opened> {
        *self.cards.lock().unwrap() += 1;
        Some(crate::Opened { id: 9, wait_ms: 1 })
    }
    fn question_at_terminal(&self, _: &TaskId, _: &str, _: &str) {
        *self.notes.lock().unwrap() += 1;
    }
    fn question_requested(&self, _: &TaskId, _: &str, _: &str, _: &[(String, String)]) -> Option<crate::Opened> {
        *self.asks.lock().unwrap() += 1;
        Some(crate::Opened { id: 8, wait_ms: 1 })
    }
    fn plan_at_terminal(&self, _: &TaskId, _: &str) {
        *self.plan_notes.lock().unwrap() += 1;
    }
    fn plan_requested(&self, _: &TaskId, _: &str, _: &str, _: &str) -> Option<crate::Opened> {
        *self.plan_cards.lock().unwrap() += 1;
        Some(crate::Opened { id: 7, wait_ms: 1 })
    }
}

#[test]
fn a_present_terminal_makes_a_plan_note_once_and_leaves_the_turn_alone() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let before = r.turn;
    let got = app.plan_open(Some(&r.id), None, &r.claude_session_id, "/p/plan.md", "1. Do it", true).unwrap();
    assert_eq!(got, None);
    assert_eq!((*rec.plan_notes.lock().unwrap(), *rec.plan_cards.lock().unwrap()), (1, 0));
    assert_eq!(row(&mem, 0).turn, before);
}

#[test]
fn an_absent_terminal_gives_a_plan_card_and_the_turn_is_permission() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let got = app.plan_open(Some(&r.id), None, &r.claude_session_id, "/p/plan.md", "1. Do it", false).unwrap();
    assert_eq!(got.map(|o| o.id), Some(7));
    assert_eq!((*rec.plan_notes.lock().unwrap(), *rec.plan_cards.lock().unwrap()), (0, 1));
    assert_eq!((*rec.terminal.lock().unwrap(), *rec.cards.lock().unwrap()), (0, 0));
    assert_eq!(row(&mem, 0).turn, Turn::Permission);
}

#[test]
fn a_plan_from_another_session_reaches_neither_path() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let before = r.turn;
    let other = ClaudeSessionId::parse("00000000-0000-4000-8000-0000000000aa").unwrap();
    for flag in [true, false] {
        assert_eq!(app.plan_open(Some(&r.id), None, &other, "/p/plan.md", "1. Do it", flag).unwrap(), None);
    }
    assert_eq!((*rec.plan_notes.lock().unwrap(), *rec.plan_cards.lock().unwrap()), (0, 0));
    assert_eq!(row(&mem, 0).turn, before);
}

fn choices(n: usize) -> Vec<(String, String)> {
    (1..=n).map(|i| (format!("L{i}"), String::new())).collect()
}

#[test]
fn a_present_terminal_makes_a_question_note_once_and_leaves_the_turn_alone() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let before = r.turn;
    let got = app.question_open(Some(&r.id), None, &r.claude_session_id, "Which?", &choices(3), true).unwrap();
    assert_eq!(got, None);
    assert_eq!((*rec.notes.lock().unwrap(), *rec.asks.lock().unwrap()), (1, 0));
    assert_eq!(row(&mem, 0).turn, before);
}

#[test]
fn an_absent_terminal_gives_a_question_card_and_the_turn_is_question() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let got = app.question_open(Some(&r.id), None, &r.claude_session_id, "Which?", &choices(3), false).unwrap();
    assert_eq!(got.map(|o| o.id), Some(8));
    assert_eq!((*rec.notes.lock().unwrap(), *rec.asks.lock().unwrap()), (0, 1));
    assert_eq!(row(&mem, 0).turn, Turn::Question);
}

#[test]
fn options_out_of_bound_open_nothing_and_note_nothing() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let before = r.turn;
    let mut blank = choices(3); // no-mut: one label is blanked
    blank[1].0 = "  ".to_owned();
    for (n, list) in [(0, choices(0)), (1, choices(1)), (5, choices(5)), (1000, choices(1000)), (3, blank)] {
        for flag in [true, false] {
            let got = app.question_open(Some(&r.id), None, &r.claude_session_id, "Which?", &list, flag).unwrap();
            assert_eq!(got, None, "{n} options, flag {flag}");
        }
    }
    assert_eq!((*rec.notes.lock().unwrap(), *rec.asks.lock().unwrap()), (0, 0));
    assert_eq!(row(&mem, 0).turn, before);
    for n in [2, 4] {
        let got = app.question_open(Some(&r.id), None, &r.claude_session_id, "Which?", &choices(n), false).unwrap();
        assert_eq!(got.map(|o| o.id), Some(8), "{n} options");
    }
}

fn started(window: i64) -> (Mem, Tasks, Arc<Rec>) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let rec = Arc::new(Rec { window, ..Rec::default() });
    let app = make(&mem, &tmux).with_notifier(Arc::clone(&rec) as Arc<dyn Notifier>);
    app.create_task(&input("/w/p")).unwrap();
    (mem, app, rec)
}

#[test]
fn a_present_terminal_calls_the_terminal_method_once_and_leaves_the_turn_alone() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let before = r.turn;
    let got = app.permission_open(Some(&r.id), None, &r.claude_session_id, "Bash", "ls", true).unwrap();
    assert_eq!(got, None);
    assert_eq!((*rec.terminal.lock().unwrap(), *rec.cards.lock().unwrap()), (1, 0));
    assert_eq!(row(&mem, 0).turn, before);
}

#[test]
fn an_absent_terminal_takes_the_card_path_and_sets_the_turn() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let got = app.permission_open(Some(&r.id), None, &r.claude_session_id, "Bash", "ls", false).unwrap();
    assert_eq!(got.map(|o| o.id), Some(9));
    assert_eq!((*rec.terminal.lock().unwrap(), *rec.cards.lock().unwrap()), (0, 1));
    assert_eq!(row(&mem, 0).turn, Turn::Permission);
}

#[test]
fn another_session_reaches_neither_path() {
    let (mem, app, rec) = started(300);
    let r = row(&mem, 0);
    let other = ClaudeSessionId::parse("00000000-0000-4000-8000-0000000000aa").unwrap();
    for flag in [true, false] {
        assert_eq!(app.permission_open(Some(&r.id), None, &other, "Bash", "ls", flag).unwrap(), None);
    }
    assert_eq!((*rec.terminal.lock().unwrap(), *rec.cards.lock().unwrap()), (0, 0));
}

#[test]
fn the_presence_target_needs_a_window_and_the_own_session() {
    let (mem, app, _) = started(300);
    let r = row(&mem, 0);
    let target = app.presence_target(Some(&r.id), None, &r.claude_session_id);
    assert_eq!(target, Some((r.tmux_session.clone(), 300)));
    let other = ClaudeSessionId::parse("00000000-0000-4000-8000-0000000000aa").unwrap();
    assert_eq!(app.presence_target(Some(&r.id), None, &other), None);
    let (mem0, app0, _) = started(0);
    let r0 = row(&mem0, 0);
    assert_eq!(app0.presence_target(Some(&r0.id), None, &r0.claude_session_id), None);
    drop(mem);
}
