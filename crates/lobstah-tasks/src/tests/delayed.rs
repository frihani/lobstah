use super::input::{event, hook, id, pasted, ready, run_delayed, working};
use super::*;
use crate::delayed::Kind;
use lobstah_core::input::QUEUE_MAX;

fn edit(mem: &Mem, f: impl FnOnce(&mut TaskRecord)) {
    f(&mut mem.rows.lock().unwrap()[0]);
}

fn raw(app: &Tasks, mem: &Mem, name: &str, prompt: Option<&str>) {
    app.hook_event(Some(&row(mem, 0).id), None, &event(name, mem, prompt, Some("r"))).unwrap();
}

fn pending(app: &Tasks, mem: &Mem) -> usize {
    app.pending_inputs(&row(mem, 0)).unwrap()
}

/// A task that was resumed: runtime STARTING, turn NEW, one reminder queued.
fn resumed() -> (Mem, FakeTmux, Tasks) {
    let (mem, tmux, app) = ready();
    edit(&mem, |t| {
        t.runtime = Runtime::Starting;
        t.turn = Turn::New;
    });
    app.store.queue_input(&row(&mem, 0).id, "wake", "reminder", "2030-01-02T03:04:05Z", QUEUE_MAX).unwrap();
    (mem, tmux, app)
}

#[test]
fn session_start_pastes_nothing_inside_the_hook_and_the_delivery_pastes_once() {
    let (mem, tmux, app) = resumed();
    raw(&app, &mem, "SessionStart", None);
    assert!(pasted(&tmux, &mem).is_empty());
    assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (1, Turn::New));
    let scheduled = app.take_scheduled();
    assert_eq!(scheduled.len(), 1);
    assert_eq!(scheduled[0].settle, crate::START_SETTLE);
    app.deliver_scheduled(&scheduled[0]);
    assert_eq!(pasted(&tmux, &mem), ["wake"]);
    assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (0, Turn::Working));
    app.deliver_scheduled(&scheduled[0]);
    assert_eq!(pasted(&tmux, &mem).len(), 1);
}

#[test]
fn the_gate_is_read_again_after_the_wait_and_a_changed_task_gets_no_paste() {
    let changes: [fn(&Tasks, &Mem); 3] = [
        |_, mem| edit(mem, |t| t.runtime = Runtime::None),
        |_, mem| edit(mem, |t| t.lifecycle = Lifecycle::Done),
        |app, mem| raw(app, mem, "UserPromptSubmit", Some("typed")),
    ];
    for change in changes {
        let (mem, tmux, app) = resumed();
        raw(&app, &mem, "SessionStart", None);
        change(&app, &mem);
        run_delayed(&app);
        assert!(pasted(&tmux, &mem).is_empty());
        assert_eq!(pending(&app, &mem), 1);
    }
}

#[test]
fn a_task_has_one_pending_delivery() {
    let (mem, _tmux, app) = ready();
    let task = row(&mem, 0);
    assert!(app.schedule(&task, Kind::Start));
    assert!(!app.schedule(&task, Kind::Stop));
    assert_eq!(app.take_scheduled().len(), 1);
    assert!(app.take_scheduled().is_empty());
}

#[test]
fn a_stop_keeps_the_turn_working_so_a_second_send_queues_until_the_delivery_runs() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    assert_eq!(app.send_input(&id(&mem), "next", "telegram").unwrap(), Sent::Queued { pending: 1 });
    raw(&app, &mem, "Stop", None);
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    assert!(pasted(&tmux, &mem).is_empty());
    assert_eq!(app.send_input(&id(&mem), "later", "telegram").unwrap(), Sent::Queued { pending: 2 });
    run_delayed(&app);
    assert_eq!(pasted(&tmux, &mem), ["next"]);
    assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (1, Turn::Working));
}

#[test]
fn a_failed_delayed_paste_before_any_text_requeues_and_sets_waiting() {
    let mem = Mem::default();
    let tmux = FakeTmux { paste_fails: Some(PasteError::NothingSent(AppError::Runtime)), ..FakeTmux::default() };
    let app = two(&mem, &tmux);
    hook(&app, &mem, "SessionStart", None);
    hook(&app, &mem, "Stop", None);
    working(&app, &mem);
    app.send_input(&id(&mem), "next", "telegram").unwrap();
    raw(&app, &mem, "Stop", None);
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    run_delayed(&app);
    assert_eq!(pasted(&tmux, &mem).len(), 1);
    assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (1, Turn::Waiting));
}

/// A live, waiting task whose tmux session exists, so `esc` can send its key.
fn ready_with_session(paste_fails: Option<PasteError>) -> (Mem, FakeTmux, Tasks) {
    let mem = Mem::default();
    super::attach::seed(&mem, Runtime::Live, Turn::Waiting);
    let existing = vec![row(&mem, 0).tmux_session.as_str().to_owned()];
    let tmux = FakeTmux { existing, paste_fails, ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    (mem, tmux, app)
}

/// A Stop is pending with row "A" queued and the turn kept WORKING.
fn stop_pending(app: &Tasks, mem: &Mem) {
    working(app, mem);
    app.send_input(&id(mem), "A", "telegram").unwrap();
    raw(app, mem, "Stop", None);
    assert_eq!(row(mem, 0).turn, Turn::Working);
}

/// True when the task has no pending delivery: a new schedule starts one.
fn nothing_pending(app: &Tasks, mem: &Mem) -> bool {
    let started = app.schedule(&row(mem, 0), Kind::Stop);
    app.take_scheduled();
    app.cancel_delivery(&row(mem, 0).id);
    started
}

#[test]
fn esc_during_the_stop_wait_cancels_it_and_a_later_send_pastes_once() {
    let (mem, tmux, app) = ready_with_session(None);
    stop_pending(&app, &mem);
    app.esc_task(&id(&mem), false).unwrap();
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
    assert!(nothing_pending(&app, &mem));
    app.send_input(&id(&mem), "B", "telegram").unwrap();
    run_delayed(&app);
    assert_eq!(pasted(&tmux, &mem), ["A"]);
}

#[test]
fn esc_then_a_send_that_empties_the_queue_leaves_the_working_turn_alone() {
    let (mem, tmux, app) = ready_with_session(None);
    stop_pending(&app, &mem);
    app.esc_task(&id(&mem), false).unwrap();
    // The send pastes A and writes WORKING; B is then gone from the queue.
    assert_eq!(app.send_input(&id(&mem), "B", "telegram").unwrap(), Sent::Queued { pending: 1 });
    let b = app.store.next_input(&row(&mem, 0).id).unwrap().unwrap();
    app.store.claim_input(&row(&mem, 0).id, b.id, "2030-01-02T03:04:05Z").unwrap();
    run_delayed(&app);
    assert_eq!((row(&mem, 0).turn, pasted(&tmux, &mem)), (Turn::Working, vec!["A".to_owned()]));
}

#[test]
fn a_direct_inject_during_the_stop_wait_cancels_it() {
    let (mem, tmux, app) = ready_with_session(None);
    stop_pending(&app, &mem);
    edit(&mem, |t| t.turn = Turn::Waiting);
    assert_eq!(app.send_input(&id(&mem), "B", "telegram").unwrap(), Sent::Queued { pending: 1 });
    assert!(nothing_pending(&app, &mem));
    run_delayed(&app);
    assert_eq!((row(&mem, 0).turn, pasted(&tmux, &mem)), (Turn::Working, vec!["A".to_owned()]));
}

#[test]
fn an_uncertain_direct_inject_during_the_stop_wait_cancels_it() {
    let (mem, tmux, app) = ready_with_session(Some(PasteError::MaybeSent));
    stop_pending(&app, &mem);
    edit(&mem, |t| t.turn = Turn::Waiting);
    assert!(app.send_input(&id(&mem), "B", "telegram").is_err());
    assert!(nothing_pending(&app, &mem));
    run_delayed(&app);
    assert_eq!(pasted(&tmux, &mem).len(), 1);
    let r = row(&mem, 0);
    assert_eq!((r.lifecycle, r.turn, pending(&app, &mem)), (lobstah_core::task::Lifecycle::Open, Turn::Waiting, 1));
}

#[test]
fn a_stop_of_the_task_during_the_wait_cancels_it() {
    let (mem, tmux, app) = ready_with_session(None);
    stop_pending(&app, &mem);
    app.stop_task(&id(&mem)).unwrap();
    assert!(nothing_pending(&app, &mem));
    let r = row(&mem, 0);
    assert!(pasted(&tmux, &mem).is_empty());
    assert_eq!((r.lifecycle, r.turn, pending(&app, &mem)), (lobstah_core::task::Lifecycle::Open, Turn::Waiting, 1));
}

#[test]
fn a_typed_prompt_cancels_a_pending_stop_delivery() {
    let (mem, tmux, app) = ready();
    stop_pending(&app, &mem);
    raw(&app, &mem, "UserPromptSubmit", Some("typed"));
    run_delayed(&app);
    assert!(pasted(&tmux, &mem).is_empty());
    assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (1, Turn::Working));
    assert!(nothing_pending(&app, &mem));
}

#[test]
fn an_uncertain_paste_at_a_delayed_stop_leaves_waiting_and_the_row_delivered() {
    let (mem, tmux, app) = ready_with_session(Some(PasteError::MaybeSent));
    stop_pending(&app, &mem);
    run_delayed(&app);
    assert_eq!(pasted(&tmux, &mem), ["A"]);
    assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (0, Turn::Waiting));
    run_delayed(&app);
    assert_eq!(pasted(&tmux, &mem).len(), 1);
}

#[test]
fn a_task_deleted_during_the_wait_gets_no_paste_and_loses_its_pending_entry() {
    let (mem, tmux, app) = ready();
    stop_pending(&app, &mem);
    let task = row(&mem, 0);
    mem.rows.lock().unwrap().clear();
    run_delayed(&app);
    assert!(tmux.calls.lock().unwrap().iter().all(|c| !c.starts_with("paste:")));
    assert!(app.schedule(&task, Kind::Stop));
}

#[test]
fn a_recovery_state_during_the_wait_gets_no_paste() {
    for recovery in [Recovery::Resumable, Recovery::InterruptedWork, Recovery::Recovering] {
        let (mem, tmux, app) = ready();
        stop_pending(&app, &mem);
        edit(&mem, |t| t.recovery = recovery);
        run_delayed(&app);
        assert!(pasted(&tmux, &mem).is_empty(), "{recovery:?}");
        assert_eq!((pending(&app, &mem), row(&mem, 0).turn), (1, Turn::Working), "{recovery:?}");
    }
}

#[test]
fn a_start_then_a_stop_schedule_keep_one_entry_and_the_later_kind() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    app.send_input(&id(&mem), "next", "telegram").unwrap();
    let task = row(&mem, 0);
    assert!(app.schedule(&task, Kind::Start));
    assert!(!app.schedule(&task, Kind::Stop));
    let scheduled = app.take_scheduled();
    assert_eq!(scheduled.len(), 1);
    app.deliver_scheduled(&scheduled[0]);
    assert_eq!(pasted(&tmux, &mem), ["next"]);
    assert!(app.schedule(&task, Kind::Stop));
    let r = row(&mem, 0);
    assert_eq!((r.lifecycle, r.turn, pending(&app, &mem)), (lobstah_core::task::Lifecycle::Open, Turn::Working, 0));
}

#[path = "display.rs"]
mod display;

#[path = "first_prompt.rs"]
mod first_prompt;

#[path = "nudge.rs"]
mod nudge;

#[path = "presence.rs"]
mod presence;

#[path = "reopen.rs"]
mod reopen;

#[path = "complete_interrupted.rs"]
mod complete_interrupted;
