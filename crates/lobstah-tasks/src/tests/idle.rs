use super::firing::remind;
use super::input::{event, ready};
use super::*;
use lobstah_core::state::{Recovery, Runtime, Turn};
use std::sync::atomic::AtomicBool;

const NOW: &str = "2030-01-02T03:04:05Z";
const OLD: &str = "2030-01-02T02:54:04Z";
const EDGE: &str = "2030-01-02T02:54:05Z";

/// A name and a change that removes one candidate condition.
type Case = (&'static str, fn(&Mem));

/// A name and a change that sets up one firing route.
type Setup = (&'static str, fn(&Mem, &Tasks));

#[derive(Clone, Default)]
struct Probe {
    attached: Arc<AtomicBool>,
    fails: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

impl ClientProbe for Probe {
    fn has_clients(&self, _name: &SessionName) -> Result<bool, AppError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fails.load(Ordering::SeqCst) {
            Err(AppError::Runtime)
        } else {
            Ok(self.attached.load(Ordering::SeqCst))
        }
    }
}

/// Task 0 is live, waiting, flagged and 10 minutes 1 second idle. Its session exists. Task 1 is a second, quiet task.
fn world() -> (Mem, FakeTmux, Tasks, Probe) {
    let (mem, _, first) = ready();
    super::input::working(&first, &mem);
    super::input::hook(&first, &mem, "Stop", None);
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
    let existing: Vec<String> = mem.rows.lock().unwrap().iter().map(|t| t.tmux_session.to_string()).collect();
    let tmux = FakeTmux { existing, ..FakeTmux::default() };
    let id = row(&mem, 0).id;
    mem.reminders.set_stop_when_idle(&id, true).unwrap();
    mem.activity.touch_activity(&id, OLD).unwrap();
    (mem.clone(), tmux.clone(), make(&mem, &tmux), Probe::default())
}

fn go(app: &Tasks, probe: &Probe, dry_run: bool) -> Vec<IdleStopped> {
    app.stop_idle(NOW, dry_run, &IdleConfig { secs: 600, clients: probe }).unwrap()
}

fn kills(tmux: &FakeTmux) -> usize {
    tmux.killed.lock().unwrap().len()
}

fn flag(mem: &Mem) -> bool {
    mem.reminders.stop_when_idle(&row(mem, 0).id).unwrap()
}

#[test]
fn a_candidate_is_stopped_the_flag_is_cleared_and_the_task_stays_open() {
    let (mem, tmux, app, probe) = world();
    let got = go(&app, &probe, false);
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].task.id.clone(), got[0].already_stopped), (row(&mem, 0).id, false));
    assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a"]);
    let t = row(&mem, 0);
    assert_eq!((t.lifecycle, t.runtime, t.turn), (Lifecycle::Open, Runtime::Paused, Turn::Waiting));
    assert!(!flag(&mem));
}

#[test]
fn each_missing_condition_means_no_stop() {
    let cases: [Case; 16] = [
        ("flag off", |m| m.reminders.set_stop_when_idle(&row(m, 0).id, false).unwrap()),
        ("done", |m| m.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done),
        ("working", |m| m.rows.lock().unwrap()[0].turn = Turn::Working),
        ("question", |m| m.rows.lock().unwrap()[0].turn = Turn::Question),
        ("permission", |m| m.rows.lock().unwrap()[0].turn = Turn::Permission),
        ("paused", |m| m.rows.lock().unwrap()[0].runtime = Runtime::Paused),
        ("no runtime", |m| m.rows.lock().unwrap()[0].runtime = Runtime::None),
        ("starting", |m| m.rows.lock().unwrap()[0].runtime = Runtime::Starting),
        ("resumable", |m| m.rows.lock().unwrap()[0].recovery = Recovery::Resumable),
        ("interrupted", |m| m.rows.lock().unwrap()[0].recovery = Recovery::InterruptedWork),
        ("recovering", |m| m.rows.lock().unwrap()[0].recovery = Recovery::Recovering),
        ("empty time", |m| m.activity.touch_activity(&row(m, 0).id, "").unwrap()),
        ("bad time", |m| m.activity.touch_activity(&row(m, 0).id, "yesterday").unwrap()),
        ("future time", |m| m.activity.touch_activity(&row(m, 0).id, "2031-01-01T00:00:00Z").unwrap()),
        ("edge time", |m| m.activity.touch_activity(&row(m, 0).id, EDGE).unwrap()),
        ("recent time", |m| m.activity.touch_activity(&row(m, 0).id, NOW).unwrap()),
    ];
    for (name, change) in cases {
        let (mem, tmux, app, probe) = world();
        change(&mem);
        assert!(go(&app, &probe, false).is_empty(), "{name}");
        assert_eq!((kills(&tmux), probe.calls.load(Ordering::SeqCst)), (0, 0), "{name}");
    }
}

#[test]
fn a_task_with_no_session_is_not_stopped() {
    let (mem, _, _, probe) = world();
    let tmux = FakeTmux::default();
    assert!(go(&make(&mem, &tmux), &probe, false).is_empty());
    assert_eq!((kills(&tmux), probe.calls.load(Ordering::SeqCst)), (0, 0));
}

#[test]
fn the_boundary_is_more_than_ten_minutes() {
    let (mem, tmux, app, probe) = world();
    mem.activity.touch_activity(&row(&mem, 0).id, EDGE).unwrap();
    assert!(go(&app, &probe, false).is_empty());
    mem.activity.touch_activity(&row(&mem, 0).id, OLD).unwrap();
    assert_eq!((go(&app, &probe, false).len(), kills(&tmux)), (1, 1));
}

#[test]
fn a_state_that_changed_after_the_list_read_means_no_stop() {
    let (mem, tmux, app, probe) = world();
    *mem.change_after.lock().unwrap() = Some((1, |t| t.turn = Turn::Working));
    assert!(go(&app, &probe, false).is_empty());
    assert_eq!((row(&mem, 0).turn, kills(&tmux), probe.calls.load(Ordering::SeqCst)), (Turn::Working, 0, 0));
    assert!(flag(&mem));
}

#[test]
fn queued_input_means_no_stop() {
    let (mem, tmux, app, probe) = world();
    mem.inputs.queue_input(&row(&mem, 0).id, "later", "desktop", NOW, 100).unwrap();
    assert!(go(&app, &probe, false).is_empty());
    assert_eq!((kills(&tmux), probe.calls.load(Ordering::SeqCst)), (0, 0));
    assert!(flag(&mem));
}

#[test]
fn an_attached_client_or_a_failed_query_means_no_stop() {
    let (mem, tmux, app, probe) = world();
    probe.attached.store(true, Ordering::SeqCst);
    assert!(go(&app, &probe, false).is_empty());
    probe.attached.store(false, Ordering::SeqCst);
    probe.fails.store(true, Ordering::SeqCst);
    assert!(go(&app, &probe, false).is_empty());
    assert_eq!((kills(&tmux), probe.calls.load(Ordering::SeqCst), flag(&mem)), (0, 2, true));
    probe.fails.store(false, Ordering::SeqCst);
    assert_eq!(go(&app, &probe, false).len(), 1);
}

#[test]
fn a_dry_run_reports_the_candidate_and_changes_nothing() {
    let (mem, tmux, app, probe) = world();
    let before = row(&mem, 0);
    assert_eq!(go(&app, &probe, true).len(), 1);
    assert_eq!((kills(&tmux), flag(&mem), row(&mem, 0)), (0, true, before));
    probe.attached.store(true, Ordering::SeqCst);
    assert!(go(&app, &probe, true).is_empty(), "the client check applies to a dry run");
}

#[test]
fn a_second_run_stops_nothing() {
    let (_, tmux, app, probe) = world();
    assert_eq!(go(&app, &probe, false).len(), 1);
    assert!(go(&app, &probe, false).is_empty());
    assert_eq!(kills(&tmux), 1);
}

#[test]
fn a_failing_task_does_not_stop_the_batch() {
    let (mem, tmux, _, probe) = world();
    {
        let mut rows = mem.rows.lock().unwrap(); // no-mut: two fields are set in place
        (rows[1].runtime, rows[1].turn) = (Runtime::Live, Turn::Waiting);
    }
    let second = row(&mem, 1).id;
    mem.reminders.set_stop_when_idle(&second, true).unwrap();
    mem.activity.touch_activity(&second, OLD).unwrap();
    let broken = Mem { fail_states_for: Some(row(&mem, 0).id), ..mem.clone() };
    let got = go(&make(&broken, &tmux), &probe, false);
    assert_eq!(got.iter().map(|s| s.task.id.clone()).collect::<Vec<_>>(), [second]);
    assert!(flag(&mem), "the failed task keeps its flag");
}

#[test]
fn hooks_of_the_own_session_and_an_injection_stamp_the_activity_time() {
    let (mem, _, app) = ready();
    let id = row(&mem, 0).id;
    assert_eq!(mem.activity.last_activity(&id).unwrap(), NOW);
    mem.activity.touch_activity(&id, "").unwrap();
    let other = HookEvent {
        session_id: Some(ClaudeSessionId::parse("00000000-0000-4000-8000-0000000000aa").unwrap()),
        ..event("Stop", &mem, None, None)
    };
    app.hook_event(Some(&id), None, &other).unwrap();
    assert_eq!(mem.activity.last_activity(&id).unwrap(), "", "a foreign session does not stamp");
    app.send_input(id.as_str(), "hello", "desktop").unwrap();
    assert_eq!(mem.activity.last_activity(&id).unwrap(), NOW);
}

#[test]
fn a_failed_stamp_never_fails_the_hook() {
    let (mem, tmux) = (Mem { fail_activity: true, ..Mem::default() }, FakeTmux::default());
    let app = super::lifecycle::two(&mem, &tmux);
    super::input::hook(&app, &mem, "SessionStart", None);
    assert_eq!(row(&mem, 0).runtime, Runtime::Live);
}

#[test]
fn the_threshold_text_falls_back_to_the_default() {
    assert_eq!(idle_secs(None), 600);
    assert_eq!((idle_secs(Some("5")), idle_secs(Some(" 30 "))), (5, 30));
    for bad in ["", "x", "-1", "1.5"] {
        assert_eq!(idle_secs(Some(bad)), 600, "{bad}");
    }
}

const STALE: &str = "2030-01-01T00:00:00Z";
const PAST: &str = "2001-01-01T00:00:00Z";
const PLUS_599: &str = "2030-01-02T03:14:04Z";
const PLUS_601: &str = "2030-01-02T03:14:06Z";

fn sessions(mem: &Mem) -> Vec<String> {
    mem.rows.lock().unwrap().iter().map(|t| t.tmux_session.to_string()).collect()
}

fn idle_at(app: &Tasks, probe: &Probe, at: &str) -> usize {
    app.stop_idle(at, false, &IdleConfig { secs: 600, clients: probe }).unwrap().len()
}

/// A live waiting task with a stale activity time, and a reminder fired with a delivery that did not finish.
fn fired_badly(paste: PasteError, requeue_fails: bool) -> (Mem, FakeTmux) {
    let (mem, _, _) = ready();
    let tmux = FakeTmux { existing: sessions(&mem), paste_fails: Some(paste), ..FakeTmux::default() };
    mem.rows.lock().unwrap()[0].turn = Turn::Waiting;
    mem.activity.touch_activity(&row(&mem, 0).id, STALE).unwrap();
    mem.fail_requeue.store(requeue_fails, Ordering::SeqCst);
    let app = make(&mem, &tmux);
    remind(&app, &mem, "x", PAST, "", false);
    assert_eq!(app.fire_due(NOW, false).unwrap().fired.len(), 1);
    (mem, tmux)
}

fn assert_waits_for_the_limit(mem: &Mem, tmux: &FakeTmux) {
    let (app, probe) = (make(mem, tmux), Probe::default());
    assert_eq!((flag(mem), mem.activity.last_activity(&row(mem, 0).id).unwrap().as_str()), (true, NOW));
    assert_eq!((idle_at(&app, &probe, NOW), idle_at(&app, &probe, PLUS_599)), (0, 0));
    assert_eq!(kills(tmux), 0);
    assert_eq!(idle_at(&app, &probe, PLUS_601), 1, "the limit counts from the firing");
}

#[test]
fn an_uncertain_paste_does_not_let_the_same_run_stop_the_session() {
    let (mem, tmux) = fired_badly(PasteError::MaybeSent, false);
    assert_waits_for_the_limit(&mem, &tmux);
}

#[test]
fn a_failed_delivery_with_a_failed_requeue_does_not_let_the_same_run_stop_the_session() {
    let (mem, tmux) = fired_badly(PasteError::NothingSent(AppError::Runtime), true);
    assert_waits_for_the_limit(&mem, &tmux);
}

#[test]
fn a_failed_stamp_leaves_the_flag_off_and_the_task_is_never_stopped() {
    let mem = Mem { fail_activity: true, ..Mem::default() };
    let tmux = FakeTmux::default();
    let app = super::lifecycle::two(&mem, &tmux);
    super::input::hook(&app, &mem, "SessionStart", None);
    super::input::hook(&app, &mem, "Stop", None);
    let id = row(&mem, 0).id;
    mem.activity.touch_activity(&id, STALE).unwrap();
    mem.reminders.set_stop_when_idle(&id, true).unwrap();
    mem.rows.lock().unwrap()[0].turn = Turn::Waiting;
    remind(&app, &mem, "x", PAST, "", false);
    assert_eq!(app.fire_due(NOW, false).unwrap().fired.len(), 1);
    assert!(!flag(&mem));
    let live = FakeTmux { existing: sessions(&mem), ..FakeTmux::default() };
    assert_eq!(idle_at(&make(&mem, &live), &Probe::default(), "2031-01-01T00:00:00Z"), 0);
    assert_eq!(kills(&live), 0);
}

#[test]
fn every_route_that_marks_fired_stamps_the_activity_time() {
    let routes: [Setup; 4] = [
        ("inject", |_, _| {}),
        ("queue", |m, a| super::input::working(a, m)),
        ("resume then inject", |m, _| m.rows.lock().unwrap()[0].runtime = Runtime::None),
        ("reopen", |m, _| {
            let mut rows = m.rows.lock().unwrap(); // no-mut: two fields are set in place
            (rows[0].lifecycle, rows[0].runtime) = (Lifecycle::Done, Runtime::None);
        }),
    ];
    for (name, setup) in routes {
        let (mem, _, app) = ready();
        setup(&mem, &app);
        let id = row(&mem, 0).id;
        mem.activity.touch_activity(&id, STALE).unwrap();
        remind(&app, &mem, "x", PAST, "", false);
        assert_eq!(app.fire_due(NOW, false).unwrap().fired.len(), 1, "{name}");
        assert_eq!(mem.activity.last_activity(&id).unwrap(), NOW, "{name}");
        assert!(flag(&mem), "{name}");
    }
}

#[test]
fn one_call_stops_at_most_200_candidates_and_the_next_call_stops_the_rest() {
    let (mem, _, _, probe) = world();
    for n in 1..=200_u64 {
        let first = row(&mem, 0);
        let id = TaskId::parse(&format!("00000000-0000-4000-8000-{n:012x}")).unwrap();
        let name = SessionName::parse(&format!("lb-{n:06x}-x")).unwrap();
        mem.rows.lock().unwrap().push(TaskRecord { id: id.clone(), tmux_session: name, ..first });
        mem.reminders.set_stop_when_idle(&id, true).unwrap();
        mem.activity.touch_activity(&id, OLD).unwrap();
    }
    let tmux = FakeTmux { existing: sessions(&mem), ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    assert_eq!((idle_at(&app, &probe, NOW), kills(&tmux)), (IDLE_BATCH_MAX, IDLE_BATCH_MAX));
    assert_eq!((idle_at(&app, &probe, NOW), kills(&tmux)), (1, IDLE_BATCH_MAX + 1));
    assert_eq!(idle_at(&app, &probe, NOW), 0);
}

#[test]
fn a_manual_stop_clears_the_idle_flag() {
    let (mem, _, app, _) = world();
    assert!(flag(&mem));
    app.stop_task("000001").unwrap();
    assert!(!flag(&mem));
}
