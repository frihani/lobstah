use super::*;
use lobstah_core::input::{QUEUE_MAX, Route};
use lobstah_core::state::{Recovery, Runtime};
use lobstah_core::task::Lifecycle;

pub(super) fn event(name: &str, mem: &Mem, prompt: Option<&str>, reply: Option<&str>) -> HookEvent {
    HookEvent {
        name: name.to_owned(),
        session_id: Some(row(mem, 0).claude_session_id),
        prompt: prompt.map(str::to_owned),
        reply: reply.map(str::to_owned),
        ..HookEvent::default()
    }
}

/// Runs what the hooks scheduled, with no wait, as the daemon does after its settle time.
pub(super) fn run_delayed(app: &Tasks) {
    for scheduled in app.take_scheduled() {
        app.deliver_scheduled(&scheduled);
    }
}

pub(super) fn hook(app: &Tasks, mem: &Mem, name: &str, prompt: Option<&str>) {
    app.hook_event(Some(&row(mem, 0).id), None, &event(name, mem, prompt, Some("r"))).unwrap();
    run_delayed(app);
}

/// A live task. Its turn is waiting.
pub(super) fn ready() -> (Mem, FakeTmux, Tasks) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    hook(&app, &mem, "SessionStart", None);
    hook(&app, &mem, "Stop", None);
    (mem, tmux, app)
}

pub(super) fn id(mem: &Mem) -> String {
    row(mem, 0).id.as_str().to_owned()
}

pub(super) fn pasted(tmux: &FakeTmux, mem: &Mem) -> Vec<String> {
    let prefix = format!("paste:{}:", row(mem, 0).tmux_session);
    tmux.calls.lock().unwrap().iter().filter_map(|c| c.strip_prefix(&prefix).map(str::to_owned)).collect()
}

pub(super) fn working(app: &Tasks, mem: &Mem) {
    hook(app, mem, "UserPromptSubmit", Some("go"));
    assert_eq!(row(mem, 0).turn, Turn::Working);
}

#[test]
fn an_idle_live_task_injects_and_records_a_marker() {
    let (mem, tmux, app) = ready();
    let got = app.send_input(&id(&mem), "line one\nline two", "telegram").unwrap();
    assert_eq!(got, Sent::Injected);
    assert_eq!(pasted(&tmux, &mem), ["line one\nline two"]);
    assert_eq!(app.pending_inputs(&row(&mem, 0)).unwrap(), 0);
    assert_eq!(mem.inputs.markers(&row(&mem, 0).id).unwrap().len(), 1);
}

#[test]
fn a_working_task_queues_and_stop_delivers_in_order_and_stays_working() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    assert_eq!(app.send_input(&id(&mem), "first", "telegram").unwrap(), Sent::Queued { pending: 1 });
    assert_eq!(app.send_input(&id(&mem), "second", "reminder").unwrap(), Sent::Queued { pending: 2 });
    assert!(pasted(&tmux, &mem).is_empty());
    hook(&app, &mem, "Stop", None);
    assert_eq!(pasted(&tmux, &mem), ["first"]);
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    hook(&app, &mem, "UserPromptSubmit", Some("first"));
    hook(&app, &mem, "Stop", None);
    assert_eq!(pasted(&tmux, &mem), ["first", "second"]);
    hook(&app, &mem, "Stop", None);
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
    assert_eq!(pasted(&tmux, &mem).len(), 2);
}

#[test]
fn an_empty_queue_leaves_stop_as_before() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    hook(&app, &mem, "Stop", None);
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
    assert!(pasted(&tmux, &mem).is_empty());
}

#[test]
fn question_permission_and_error_turns_queue() {
    for turn in [Turn::Question, Turn::Permission, Turn::Error] {
        let (mem, tmux, app) = ready();
        mem.rows.lock().unwrap()[0].turn = turn;
        let want = if turn == Turn::Error { Sent::QueuedWithError { pending: 1 } } else { Sent::Queued { pending: 1 } };
        assert_eq!(app.send_input(&id(&mem), "x", "desktop").unwrap(), want, "{turn:?}");
        assert!(pasted(&tmux, &mem).is_empty());
    }
}

#[test]
fn the_three_unbuilt_routes_refuse_and_write_nothing() {
    let cases = [
        (Lifecycle::Done, Recovery::None, Runtime::Live, Route::NeedsReopen),
        (Lifecycle::Open, Recovery::InterruptedWork, Runtime::None, Route::NeedsRecovery),
        (Lifecycle::Open, Recovery::None, Runtime::Paused, Route::ResumeThenInject),
        (Lifecycle::Open, Recovery::None, Runtime::None, Route::ResumeThenInject),
    ];
    for (lifecycle, recovery, runtime, route) in cases {
        let (mem, tmux, app) = ready();
        {
            let mut rows = mem.rows.lock().unwrap(); // no-mut: the rows are edited in place
            rows[0].lifecycle = lifecycle;
            rows[0].recovery = recovery;
            rows[0].runtime = runtime;
        }
        assert_eq!(app.send_input(&id(&mem), "x", "desktop").unwrap(), Sent::Refused(route));
        assert_eq!(app.pending_inputs(&row(&mem, 0)).unwrap(), 0);
        assert!(pasted(&tmux, &mem).is_empty());
    }
}

#[test]
fn a_failed_paste_keeps_the_input_and_the_next_send_retries_in_order() {
    let (mem, tmux, _) = ready();
    let failing = FakeTmux { fail: true, calls: std::sync::Arc::clone(&tmux.calls), ..FakeTmux::default() };
    let app = make(&mem, &failing);
    let got = app.send_input(&id(&mem), "keep me", "telegram").unwrap();
    assert_eq!(got, Sent::PasteFailed { pending: 1 });
    assert!(mem.inputs.markers(&row(&mem, 0).id).unwrap().is_empty());
    assert_eq!(pasted(&tmux, &mem).len(), 1);
    let app = make(&mem, &tmux);
    assert_eq!(app.send_input(&id(&mem), "next", "telegram").unwrap(), Sent::Queued { pending: 1 });
    assert_eq!(pasted(&tmux, &mem), ["keep me", "keep me"]);
}

#[test]
fn the_queue_holds_at_most_one_hundred_and_the_error_has_no_text() {
    let (mem, _, app) = ready();
    working(&app, &mem);
    for _ in 0..QUEUE_MAX {
        assert!(matches!(app.send_input(&id(&mem), "secret-x", "desktop").unwrap(), Sent::Queued { .. }));
    }
    let err = app.send_input(&id(&mem), "secret-y", "desktop").unwrap_err();
    assert!(err.to_string().contains("100") && !err.to_string().contains("secret"));
    assert_eq!(app.pending_inputs(&row(&mem, 0)).unwrap(), QUEUE_MAX);
}

#[test]
fn bad_text_and_bad_source_are_refused() {
    let (mem, _, app) = ready();
    for text in ["", "  ", "a\u{1b}b"] {
        assert!(matches!(app.send_input(&id(&mem), text, "desktop"), Err(AppError::InvalidInput(_))));
    }
    assert!(matches!(app.send_input(&id(&mem), "x", "nope"), Err(AppError::InvalidInput(_))));
    assert!(matches!(app.send_input("zzzz", "x", "desktop"), Err(AppError::NotFound)));
}

#[test]
fn a_prompt_matches_and_consumes_its_marker_once_even_with_an_envelope() {
    let (mem, _, app) = ready();
    app.send_input(&id(&mem), "do it\nnow ", "reminder").unwrap();
    let task = row(&mem, 0);
    let wrapped = "<pasted_content id=\"3\">\ndo it\nnow</pasted_content>";
    assert_eq!(app.consume_marker(&task, "typed by hand"), None);
    assert_eq!(app.consume_marker(&task, wrapped).as_deref(), Some("reminder"));
    assert_eq!(app.consume_marker(&task, wrapped), None);
}

#[test]
fn the_prompt_hook_consumes_the_marker() {
    let (mem, _, app) = ready();
    app.send_input(&id(&mem), "hello", "telegram").unwrap();
    hook(&app, &mem, "UserPromptSubmit", Some("hello"));
    assert!(mem.inputs.markers(&row(&mem, 0).id).unwrap().is_empty());
}

#[test]
fn an_expired_marker_does_not_match_and_is_removed() {
    let (mem, _, app) = ready();
    let task = row(&mem, 0);
    mem.inputs.add_marker(&task.id, "old", "reminder", "2030-01-02T02:00:00Z").unwrap();
    assert_eq!(app.consume_marker(&task, "old"), None);
    assert!(mem.inputs.markers(&task.id).unwrap().is_empty());
}

#[test]
fn deleting_the_task_drops_its_queue() {
    let (mem, _, app) = ready();
    working(&app, &mem);
    app.send_input(&id(&mem), "x", "desktop").unwrap();
    let task = row(&mem, 0);
    mem.delete(&task.id).unwrap();
    assert_eq!(app.pending_inputs(&task).unwrap(), 0);
}

fn failing_tmux(tmux: &FakeTmux) -> FakeTmux {
    FakeTmux { fail: true, calls: std::sync::Arc::clone(&tmux.calls), ..FakeTmux::default() }
}

fn cycle(app: &Tasks, mem: &Mem) {
    hook(app, mem, "UserPromptSubmit", Some("go"));
    hook(app, mem, "Stop", None);
}

#[test]
fn a_failed_claim_pastes_nothing_and_the_turn_waits_and_nothing_loops() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    app.send_input(&id(&mem), "held", "telegram").unwrap();
    mem.fail_claim.store(true, std::sync::atomic::Ordering::SeqCst);
    hook(&app, &mem, "Stop", None);
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
    cycle(&app, &mem);
    assert!(pasted(&tmux, &mem).is_empty());
    assert_eq!(app.pending_inputs(&row(&mem, 0)).unwrap(), 1);
    mem.fail_claim.store(false, std::sync::atomic::Ordering::SeqCst);
    cycle(&app, &mem);
    assert_eq!(pasted(&tmux, &mem), ["held"]);
}

#[test]
fn a_failed_paste_after_the_claim_puts_the_row_back_and_the_turn_waits() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    app.send_input(&id(&mem), "again", "telegram").unwrap();
    let bad = make(&mem, &failing_tmux(&tmux));
    hook(&bad, &mem, "Stop", None);
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
    assert_eq!(app.pending_inputs(&row(&mem, 0)).unwrap(), 1);
    assert_eq!(pasted(&tmux, &mem), ["again"]);
}

#[test]
fn a_failed_revert_loses_the_input_and_never_pastes_it_twice() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    app.send_input(&id(&mem), "lost", "telegram").unwrap();
    mem.fail_requeue.store(true, std::sync::atomic::Ordering::SeqCst);
    let bad = make(&mem, &failing_tmux(&tmux));
    hook(&bad, &mem, "Stop", None);
    assert_eq!(app.pending_inputs(&row(&mem, 0)).unwrap(), 0);
    cycle(&app, &mem);
    cycle(&app, &mem);
    assert_eq!(pasted(&tmux, &mem).len(), 1);
}

#[test]
fn two_stops_in_a_row_never_paste_one_row_twice() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    app.send_input(&id(&mem), "once", "telegram").unwrap();
    hook(&app, &mem, "Stop", None);
    hook(&app, &mem, "Stop", None);
    hook(&app, &mem, "Stop", None);
    assert_eq!(pasted(&tmux, &mem), ["once"]);
}

#[test]
fn a_second_send_queues_because_the_first_set_the_turn_working() {
    let (mem, tmux, app) = ready();
    assert_eq!(app.send_input(&id(&mem), "a", "desktop").unwrap(), Sent::Injected);
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    assert_eq!(app.send_input(&id(&mem), "b", "desktop").unwrap(), Sent::Queued { pending: 1 });
    assert_eq!(pasted(&tmux, &mem), ["a"]);
    hook(&app, &mem, "UserPromptSubmit", Some("a"));
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    hook(&app, &mem, "Stop", None);
    assert_eq!(pasted(&tmux, &mem), ["a", "b"]);
    assert_eq!(row(&mem, 0).turn, Turn::Working);
}

#[test]
fn stop_delivers_only_for_an_open_task_with_a_clean_recovery() {
    for (lifecycle, recovery) in [(Lifecycle::Done, Recovery::None), (Lifecycle::Open, Recovery::InterruptedWork)] {
        let (mem, tmux, app) = ready();
        working(&app, &mem);
        app.send_input(&id(&mem), "stays", "desktop").unwrap();
        {
            let mut rows = mem.rows.lock().unwrap(); // no-mut: the rows are edited in place
            rows[0].lifecycle = lifecycle;
            rows[0].recovery = recovery;
        }
        hook(&app, &mem, "Stop", None);
        assert!(pasted(&tmux, &mem).is_empty(), "{lifecycle:?} {recovery:?}");
        assert_eq!(app.pending_inputs(&row(&mem, 0)).unwrap(), 1);
    }
}

#[test]
fn a_claim_error_is_a_storage_error_and_pastes_nothing() {
    let (mem, tmux, app) = ready();
    mem.fail_claim.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(app.send_input(&id(&mem), "x", "desktop"), Err(AppError::Storage));
    assert!(pasted(&tmux, &mem).is_empty());
}

#[test]
fn a_read_error_is_a_storage_error_and_pastes_nothing() {
    let (mem, tmux, app) = ready();
    mem.fail_next.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(app.send_input(&id(&mem), "x", "desktop"), Err(AppError::Storage));
    assert!(pasted(&tmux, &mem).is_empty());
}

fn uncertain_tmux(tmux: &FakeTmux) -> FakeTmux {
    FakeTmux {
        paste_fails: Some(PasteError::MaybeSent),
        calls: std::sync::Arc::clone(&tmux.calls),
        ..FakeTmux::default()
    }
}

/// After an uncertain paste: the row is delivered, a later send and a later Stop never paste it again.
fn assert_uncertain_paste_is_at_most_once(mem: &Mem, tmux: &FakeTmux, app: &Tasks) {
    let bad = make(mem, &uncertain_tmux(tmux));
    assert_eq!(bad.send_input(&id(mem), "once", "telegram"), Err(AppError::Runtime));
    assert_eq!(pasted(tmux, mem), ["once"]);
    assert_eq!(app.pending_inputs(&row(mem, 0)).unwrap(), 0);
    assert_ne!(row(mem, 0).turn, Turn::Working);
    assert_eq!(app.send_input(&id(mem), "later", "telegram").unwrap(), Sent::Injected);
    hook(app, mem, "UserPromptSubmit", Some("later"));
    hook(app, mem, "Stop", None);
    hook(app, mem, "Stop", None);
    assert_eq!(pasted(tmux, mem), ["once", "later"]);
}

#[test]
fn an_enter_failure_after_a_good_paste_keeps_the_row_delivered_and_never_pastes_it_again() {
    let (mem, tmux, app) = ready();
    assert_uncertain_paste_is_at_most_once(&mem, &tmux, &app);
}

#[test]
fn a_paste_buffer_time_out_keeps_the_row_delivered_and_never_pastes_it_again() {
    let (mem, tmux, app) = ready();
    working(&app, &mem);
    app.send_input(&id(&mem), "held", "telegram").unwrap();
    let bad = make(&mem, &uncertain_tmux(&tmux));
    hook(&bad, &mem, "Stop", None);
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
    assert_eq!(app.pending_inputs(&row(&mem, 0)).unwrap(), 0);
    cycle(&app, &mem);
    cycle(&app, &mem);
    assert_eq!(pasted(&tmux, &mem), ["held"]);
}

#[test]
fn recording_a_marker_removes_the_expired_markers_of_the_task() {
    let (mem, _, app) = ready();
    let task = row(&mem, 0);
    mem.inputs.add_marker(&task.id, "old", "reminder", "2030-01-02T02:00:00Z").unwrap();
    app.send_input(&id(&mem), "fresh", "desktop").unwrap();
    let left = mem.inputs.markers(&task.id).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].text, "fresh");
}

struct Receipts(Mutex<usize>);

impl crate::Notifier for Receipts {
    fn surface_changed(&self, _id: &lobstah_core::ids::TaskId, _title: &str, _phase: lobstah_core::channel::Phase) {}

    fn input_delivered(&self, _id: &lobstah_core::ids::TaskId) {
        *self.0.lock().unwrap() += 1;
    }
}

fn with_receipts(app: Tasks) -> (Tasks, Arc<Receipts>) {
    let r = Arc::new(Receipts(Mutex::new(0)));
    (app.with_notifier(Arc::clone(&r) as Arc<dyn crate::Notifier>), r)
}

fn count(r: &Receipts) -> usize {
    *r.0.lock().unwrap()
}

#[test]
fn a_telegram_injection_gets_one_receipt_and_other_sources_get_none() {
    let (mem, _tmux, app) = ready();
    let (app, r) = with_receipts(app);
    assert_eq!(app.send_input(&id(&mem), "one", "desktop").unwrap(), Sent::Injected);
    assert_eq!(count(&r), 0);
    hook(&app, &mem, "Stop", None);
    assert_eq!(app.send_input(&id(&mem), "two", "telegram").unwrap(), Sent::Injected);
    assert_eq!(count(&r), 1);
    hook(&app, &mem, "Stop", None);
    for source in ["reminder", "recovery"] {
        assert_eq!(app.send_input(&id(&mem), "x", source).unwrap(), Sent::Injected);
        hook(&app, &mem, "Stop", None);
    }
    assert_eq!(count(&r), 1);
}

#[test]
fn a_queued_telegram_input_gets_its_receipt_when_the_queue_drains() {
    let (mem, tmux, app) = ready();
    let (app, r) = with_receipts(app);
    working(&app, &mem);
    assert!(matches!(app.send_input(&id(&mem), "later", "telegram").unwrap(), Sent::Queued { .. }));
    assert_eq!(count(&r), 0);
    hook(&app, &mem, "Stop", None);
    assert_eq!(pasted(&tmux, &mem), ["later"]);
    assert_eq!(count(&r), 1);
}
