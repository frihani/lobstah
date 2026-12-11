//! The first prompt of a new Telegram task: queued at create, pasted only by the settled start delivery.

use super::super::input::{event, pasted};
use super::super::*;
use crate::{FirstPrompt, Notifier};
use lobstah_core::channel::Phase;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Receipts(Mutex<Vec<TaskId>>, Mutex<Vec<bool>>);

impl Notifier for Receipts {
    fn surface_changed(&self, _: &TaskId, _: &str, _: Phase) {}
    fn input_delivered(&self, id: &TaskId) {
        self.0.lock().unwrap().push(id.clone());
    }
    fn input_failed(&self, _: &TaskId, lost: bool) {
        self.1.lock().unwrap().push(lost);
    }
}

fn session_start(app: &Tasks, mem: &Mem) {
    app.hook_event(Some(&row(mem, 0).id), None, &event("SessionStart", mem, None, Some("r"))).unwrap();
}

fn pending(app: &Tasks, mem: &Mem) -> usize {
    app.pending_inputs(&row(mem, 0)).unwrap()
}

fn made(tmux: FakeTmux, source: &str) -> (Mem, FakeTmux, Tasks, Arc<Receipts>) {
    let (mem, receipts) = (Mem::default(), Arc::new(Receipts::default()));
    let app = make(&mem, &tmux).with_notifier(Arc::clone(&receipts) as Arc<dyn Notifier>);
    let got = app.create_with_prompt(&input("/w/p"), "first", source).unwrap();
    assert_eq!(got.1, FirstPrompt::Queued);
    (mem, tmux, app, receipts)
}

#[test]
fn a_queued_telegram_first_prompt_pastes_nothing_in_the_hook_and_the_start_delivery_pastes_it_once() {
    let (mem, tmux, app, receipts) = made(FakeTmux::default(), "telegram");
    assert_eq!(pending(&app, &mem), 1);
    session_start(&app, &mem);
    assert!(pasted(&tmux, &mem).is_empty());
    let scheduled = app.take_scheduled();
    assert_eq!(scheduled.len(), 1);
    assert_eq!(scheduled[0].settle, crate::START_SETTLE);
    app.deliver_scheduled(&scheduled[0]);
    assert_eq!(pasted(&tmux, &mem), ["first"]);
    assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (0, Turn::Working));
    app.deliver_scheduled(&scheduled[0]);
    assert_eq!(pasted(&tmux, &mem).len(), 1);
    assert_eq!(receipts.0.lock().unwrap().len(), 1);
}

#[test]
fn a_queued_desktop_head_is_not_delivered_at_start() {
    let (mem, tmux, app, receipts) = made(FakeTmux::default(), "desktop");
    session_start(&app, &mem);
    assert!(app.take_scheduled().is_empty());
    assert!(pasted(&tmux, &mem).is_empty());
    assert_eq!(pending(&app, &mem), 1);
    assert!(receipts.0.lock().unwrap().is_empty());
}

fn failed_start(source: &str, requeue_fails: bool) -> (Mem, Arc<Receipts>) {
    let tmux = FakeTmux { paste_fails: Some(PasteError::NothingSent(AppError::Runtime)), ..FakeTmux::default() };
    let (mem, _tmux, app, receipts) = made(tmux, source);
    session_start(&app, &mem);
    mem.fail_requeue.store(requeue_fails, std::sync::atomic::Ordering::SeqCst);
    for scheduled in app.take_scheduled() {
        app.deliver_scheduled(&scheduled);
    }
    (mem, receipts)
}

#[test]
fn a_failed_delayed_paste_before_any_text_leaves_the_first_prompt_queued_and_tells_the_user_once() {
    let (mem, receipts) = failed_start("telegram", false);
    let app = make(&mem, &FakeTmux::default());
    assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (1, Turn::New));
    assert!(receipts.0.lock().unwrap().is_empty());
    assert_eq!(*receipts.1.lock().unwrap(), [false]);
}

#[test]
fn a_lost_delayed_paste_tells_the_user_it_was_lost() {
    let (mem, receipts) = failed_start("telegram", true);
    assert_eq!(*receipts.1.lock().unwrap(), [true]);
    assert!(receipts.0.lock().unwrap().is_empty());
    let _ = mem;
}

#[test]
fn a_failed_delayed_paste_of_a_reminder_row_gives_no_notice() {
    let (_mem, receipts) = failed_start("reminder", false);
    assert!(receipts.1.lock().unwrap().is_empty());
}

#[test]
fn a_session_that_fails_to_start_makes_no_task_and_queues_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux { fail: true, ..FakeTmux::default() });
    let got = make(&mem, &tmux).create_with_prompt(&input("/w/p"), "first", "telegram");
    assert_eq!(got, Err(AppError::Runtime));
    assert!(mem.rows.lock().unwrap().is_empty());
}

#[test]
fn a_bad_text_or_source_creates_no_task() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    assert!(app.create_with_prompt(&input("/w/p"), "  ", "telegram").is_err());
    assert!(app.create_with_prompt(&input("/w/p"), "a\u{7}b", "telegram").is_err());
    assert!(app.create_with_prompt(&input("/w/p"), "ok", "nobody").is_err());
    assert!(mem.rows.lock().unwrap().is_empty());
}

#[test]
fn a_send_whose_paste_and_requeue_both_fail_reports_lost() {
    let tmux = FakeTmux { paste_fails: Some(PasteError::NothingSent(AppError::Runtime)), ..FakeTmux::default() };
    let (mem, _tmux, app, _receipts) = made(tmux, "telegram");
    session_start(&app, &mem);
    mem.fail_requeue.store(true, std::sync::atomic::Ordering::SeqCst);
    let id = row(&mem, 0).id.as_str().to_owned();
    assert_eq!(app.send_input(&id, "more", "telegram").unwrap(), Sent::Lost);
}
