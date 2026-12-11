//! The reminder nudge and the topic sweep: what the use case asks of the notifier.

use super::super::*;
use super::firing::remind;
use crate::Notifier;
use lobstah_core::channel::{Phase, nudge};
use std::sync::{Arc, Mutex};

const NOW: &str = "2030-01-02T03:04:05Z";
const PAST: &str = "2001-01-01T00:00:00Z";

#[derive(Default)]
struct Rec {
    stuck: Mutex<Vec<(String, String)>>,
    sweeps: Mutex<Vec<i64>>,
}

impl Notifier for Rec {
    fn surface_changed(&self, _: &TaskId, _: &str, _: Phase) {}
    fn reminder_stuck(&self, _: &TaskId, reminder: &str, text: &str) -> bool {
        self.stuck.lock().unwrap().push((reminder.to_owned(), text.to_owned()));
        true
    }
    fn sweep_finished_topics(&self, now_s: i64) -> usize {
        self.sweeps.lock().unwrap().push(now_s);
        3
    }
}

fn started() -> (Mem, Tasks, Arc<Rec>) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let rec = Arc::new(Rec::default());
    let app = make(&mem, &tmux).with_notifier(Arc::clone(&rec) as Arc<dyn Notifier>);
    app.create_task(&input("/w/n")).unwrap();
    (mem, app, rec)
}

fn edit(mem: &Mem, f: impl FnOnce(&mut TaskRecord)) {
    f(&mut mem.rows.lock().unwrap()[0]);
}

fn needs_recovery(mem: &Mem) {
    edit(mem, |t| t.recovery = Recovery::InterruptedWork);
}

fn short(mem: &Mem) -> String {
    let t = row(mem, 0);
    nudge::recovery_reason(&t.title, &t.short_id.to_string())
}

#[test]
fn a_due_reminder_on_a_task_that_needs_recovery_nudges_once_with_its_text() {
    let (mem, app, rec) = started();
    needs_recovery(&mem);
    let item = remind(&app, &mem, "check the build", PAST, "", false);
    let report = app.fire_due(NOW, false).unwrap();
    assert_eq!(report.needs_recover.len(), 1);
    let sent = rec.stuck.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, item.row.id);
    assert!(sent[0].1.contains("check the build") && sent[0].1.contains(&short(&mem)), "{}", sent[0].1);
}

#[test]
fn a_reminder_that_has_the_mark_calls_nothing() {
    let (mem, app, rec) = started();
    needs_recovery(&mem);
    let marked = ReminderRow {
        id: "a0000000-0000-4000-8000-000000000001".to_owned(),
        task_id: row(&mem, 0).id,
        prompt: lobstah_core::reminder::wrap("p"),
        created_at: PAST.to_owned(),
        due_at: PAST.to_owned(),
        fired_at: String::new(),
        fired_via: String::new(),
        cancelled_at: String::new(),
        recur: String::new(),
        keep_open: false,
        stuck_notified_at: PAST.to_owned(),
    };
    mem.insert_reminder(&marked).unwrap();
    assert_eq!(app.fire_due(NOW, false).unwrap().needs_recover.len(), 1);
    assert!(rec.stuck.lock().unwrap().is_empty());
}

#[test]
fn a_dry_run_calls_nothing() {
    let (mem, app, rec) = started();
    needs_recovery(&mem);
    remind(&app, &mem, "check", PAST, "", false);
    assert_eq!(app.fire_due(NOW, true).unwrap().needs_recover.len(), 1);
    assert!(rec.stuck.lock().unwrap().is_empty());
}

#[test]
fn a_failed_turn_nudges_with_the_failed_turn_reason() {
    let (mem, app, rec) = started();
    edit(&mem, |t| (t.runtime, t.turn) = (Runtime::Live, Turn::Error));
    remind(&app, &mem, "check", PAST, "", false);
    assert_eq!(app.fire_due(NOW, false).unwrap().turn_failed.len(), 1);
    let t = row(&mem, 0);
    let reason = nudge::failed_reason(&t.title, &t.short_id.to_string());
    let sent = rec.stuck.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].1.contains(&reason), "{}", sent[0].1);
}

#[test]
fn the_sweep_calls_the_notifier_once_and_returns_its_count() {
    let (_mem, app, rec) = started();
    assert_eq!(app.sweep_topics(), 3);
    assert_eq!(rec.sweeps.lock().unwrap().len(), 1);
}
