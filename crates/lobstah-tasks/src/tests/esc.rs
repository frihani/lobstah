use super::attach::{NAME, nothing_started_or_killed, seed, with_sessions};
use super::*;
use std::time::Duration;

const FAST: EscWait = EscWait { poll: Duration::from_millis(5), grace: Duration::from_millis(60) };

fn keys(tmux: &FakeTmux) -> Vec<String> {
    tmux.calls.lock().unwrap().iter().filter(|c| c.starts_with("key:")).cloned().collect()
}

fn task(mem: &Mem) -> TaskRecord {
    mem.rows.lock().unwrap()[0].clone()
}

#[test]
fn a_task_that_is_not_working_is_idle_and_gets_no_key() {
    for turn in [Turn::New, Turn::Waiting, Turn::Error, Turn::Question, Turn::Permission] {
        let mem = Mem::default();
        seed(&mem, Runtime::Live, turn);
        let (app, tmux) = with_sessions(&mem, &[NAME]);
        let before = task(&mem);
        assert!(matches!(app.esc_task("000001", FAST).unwrap(), EscOutcome::Idle(_)), "{turn:?}");
        assert!(keys(&tmux).is_empty() && nothing_started_or_killed(&tmux));
        assert_eq!(task(&mem), before);
    }
}

#[test]
fn a_turn_that_closes_in_time_keeps_the_session() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    let wait = EscWait { poll: Duration::from_millis(5), grace: Duration::from_secs(5) };
    let out = std::thread::scope(|s| {
        let h = s.spawn(|| app.esc_task("000001", wait));
        // The Stop hook closes the turn while the call waits.
        std::thread::sleep(Duration::from_millis(40));
        mem.rows.lock().unwrap()[0].turn = Turn::Waiting;
        h.join().unwrap()
    });
    assert!(matches!(out.unwrap(), EscOutcome::Interrupted(t) if t.turn == Turn::Waiting));
    assert_eq!(keys(&tmux), [format!("key:{NAME}:CtrlC")]);
    assert!(nothing_started_or_killed(&tmux));
    assert_eq!((task(&mem).runtime, task(&mem).recovery), (Runtime::Live, Recovery::None));
}

#[test]
fn a_turn_that_stays_working_restarts_the_session_and_never_sets_recovery() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    let out = app.esc_task("000001", FAST).unwrap();
    assert!(matches!(out, EscOutcome::Restarted(_)));
    // The second interrupt is SPEC 77.1 rule 8.
    assert_eq!(keys(&tmux), [format!("key:{NAME}:CtrlC"), format!("key:{NAME}:CtrlC")]);
    // The fake keeps the session after the kill, so the attach step may kill the same name again.
    assert_eq!(tmux.killed.lock().unwrap().first().map(String::as_str), Some(NAME));
    assert_eq!(tmux.created.lock().unwrap().len(), 1);
    let end = task(&mem);
    assert_eq!((end.lifecycle, end.runtime, end.recovery), (Lifecycle::Open, Runtime::Starting, Recovery::None));
}

#[test]
fn no_session_means_no_key_and_the_fallback_runs() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, tmux) = with_sessions(&mem, &[]);
    assert!(matches!(app.esc_task("000001", FAST).unwrap(), EscOutcome::Restarted(_)));
    assert!(keys(&tmux).is_empty());
}

#[test]
fn a_failed_key_runs_the_fallback() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let tmux = FakeTmux { existing: vec![NAME.to_owned()], fail: true, ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    // `fail` also fails the create step, so the fallback reports the tmux error.
    assert_eq!(app.esc_task("000001", FAST), Err(AppError::Runtime));
    // The first key failed, and the fallback presses again (SPEC 77.1 rule 8).
    assert_eq!(keys(&tmux).len(), 2);
}

#[test]
fn an_unknown_selector_is_not_found() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, _) = with_sessions(&mem, &[NAME]);
    assert_eq!(app.esc_task("zzzz", FAST), Err(AppError::NotFound));
}

#[test]
fn stop_report_tells_whether_a_runtime_was_running() {
    let cases = [(Runtime::Live, true), (Runtime::Starting, true), (Runtime::Paused, false), (Runtime::None, false)];
    for (runtime, was) in cases {
        let mem = Mem::default();
        seed(&mem, runtime, Turn::Working);
        let (app, tmux) = with_sessions(&mem, &[NAME]);
        let (after, got) = app.stop_report("000001").unwrap();
        assert_eq!(got, was, "{runtime:?}");
        assert_eq!(after.turn, Turn::Waiting);
        assert_eq!(*tmux.killed.lock().unwrap(), [NAME]);
    }
}

/// One poll, then the fallback. `change` runs after the poll read, so the fallback sees its effect.
const ONE_POLL: EscWait = EscWait { poll: Duration::from_millis(1), grace: Duration::from_millis(1) };

/// Seeds a working task, arms `change` for after the poll (reads: lock, poll), and runs esc.
fn esc_with_change(change: fn(&mut TaskRecord), tmux_fail: bool) -> (Result<EscOutcome, AppError>, FakeTmux, Mem) {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let tmux = FakeTmux { existing: vec![NAME.to_owned()], fail: tmux_fail, ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    *mem.change_after.lock().unwrap() = Some((2, change));
    let out = app.esc_task("000001", ONE_POLL);
    (out, tmux, mem)
}

#[test]
fn a_turn_that_closed_after_the_last_poll_ends_nothing() {
    let (out, tmux, _) = esc_with_change(|t| t.turn = Turn::Waiting, false);
    assert!(matches!(out.unwrap(), EscOutcome::Interrupted(t) if t.turn == Turn::Waiting));
    assert_eq!(keys(&tmux).len(), 1);
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn a_runtime_that_changed_during_the_wait_is_not_killed() {
    let (out, tmux, mem) = esc_with_change(|t| t.runtime_id = Some(RuntimeId::from_bytes([9; 16])), false);
    assert!(matches!(out.unwrap(), EscOutcome::Interrupted(_)));
    assert_eq!(keys(&tmux).len(), 1);
    assert!(nothing_started_or_killed(&tmux));
    assert_eq!(task(&mem).turn, Turn::Working);
}

#[test]
fn a_task_done_during_the_wait_is_not_killed() {
    let (out, tmux, _) = esc_with_change(|t| t.lifecycle = Lifecycle::Done, false);
    assert!(matches!(out.unwrap(), EscOutcome::Interrupted(t) if t.lifecycle == Lifecycle::Done));
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn a_task_still_working_gets_one_more_key_then_one_kill_then_one_attach() {
    let (out, tmux, _) = esc_with_change(|_| {}, false);
    assert!(matches!(out.unwrap(), EscOutcome::Restarted(_)));
    let calls = tmux.calls.lock().unwrap().clone();
    let steps: Vec<&str> = calls
        .iter()
        .map(String::as_str)
        .filter(|c| c.starts_with("key:") || c.starts_with("kill:") || c.starts_with("create:"))
        .collect();
    let key = format!("key:{NAME}:CtrlC");
    assert_eq!(steps[0], key);
    assert_eq!(steps[1], key);
    assert!(steps[2].starts_with("kill:"), "{steps:?}");
    assert_eq!(steps.iter().filter(|c| c.starts_with("create:")).count(), 1);
    assert!(steps.last().is_some_and(|c| c.starts_with("create:")));
}

#[test]
fn a_failed_first_key_runs_the_fallback_with_the_re_check() {
    // The change closes the turn before the fallback read, so nothing is ended although the key failed.
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let tmux = FakeTmux { existing: vec![NAME.to_owned()], fail: true, ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    *mem.change_after.lock().unwrap() = Some((1, |t| t.turn = Turn::Waiting));
    assert!(matches!(app.esc_task("000001", ONE_POLL).unwrap(), EscOutcome::Interrupted(_)));
    assert_eq!(keys(&tmux).len(), 1);
    assert!(tmux.killed.lock().unwrap().is_empty() && tmux.created.lock().unwrap().is_empty());
}

#[test]
fn a_crash_paused_working_task_is_refused_and_unchanged() {
    let mem = Mem::default();
    seed(&mem, Runtime::Paused, Turn::Working);
    mem.rows.lock().unwrap()[0].recovery = Recovery::InterruptedWork;
    let (app, tmux) = with_sessions(&mem, &[]);
    let before = task(&mem);
    assert_eq!(app.esc_task("000001", FAST), Err(AppError::RecoveryRequired));
    assert_eq!(task(&mem), before);
    assert!(keys(&tmux).is_empty() && nothing_started_or_killed(&tmux));
}

#[test]
fn a_stop_that_changes_no_state_writes_nothing() {
    let mem = Mem::default();
    seed(&mem, Runtime::Paused, Turn::Waiting);
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    let before = task(&mem);
    let writes = mem.writes.load(Ordering::SeqCst);
    let (after, was) = app.stop_report("000001").unwrap();
    assert!(!was);
    assert_eq!(mem.writes.load(Ordering::SeqCst), writes);
    assert_eq!((task(&mem), after.updated_at), (before.clone(), before.updated_at));
    assert_eq!(*tmux.killed.lock().unwrap(), [NAME]);
}
