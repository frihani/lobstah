//! `complete_if_interrupted`: the check and the completion run under one lock.

use super::super::attach::{NAME, seed, with_sessions};
use super::super::*;
use crate::Closed;
use lobstah_core::state::Recovery;

fn interrupted() -> (Mem, Tasks, FakeTmux) {
    let mem = Mem::default();
    seed(&mem, Runtime::Interrupted, Turn::Working);
    mem.rows.lock().unwrap()[0].recovery = Recovery::InterruptedWork;
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    (mem, app, tmux)
}

fn killed(tmux: &FakeTmux) -> usize {
    tmux.killed.lock().unwrap().len()
}

#[test]
fn an_interrupted_open_task_is_completed() {
    let (mem, app, tmux) = interrupted();
    let got = app.complete_if_interrupted("000001").unwrap();
    assert!(matches!(got, Closed::Done(ref m) if m.changed), "{got:?}");
    let end = mem.rows.lock().unwrap()[0].clone();
    assert_eq!((end.lifecycle, end.runtime), (Lifecycle::Done, Runtime::None));
    assert_eq!(killed(&tmux), 1);
}

#[test]
fn a_starting_or_live_runtime_is_not_completed_and_never_killed() {
    for runtime in [Runtime::Starting, Runtime::Live] {
        let (mem, app, tmux) = interrupted();
        mem.rows.lock().unwrap()[0].runtime = runtime;
        let before = mem.rows.lock().unwrap()[0].clone();
        assert_eq!(app.complete_if_interrupted("000001").unwrap(), Closed::NotNeeded, "{runtime:?}");
        assert_eq!(mem.rows.lock().unwrap()[0], before, "{runtime:?}");
        assert_eq!(killed(&tmux), 0, "{runtime:?}");
        assert!(!tmux.calls.lock().unwrap().iter().any(|c| c.starts_with("kill:")), "{runtime:?}");
    }
}

#[test]
fn a_done_task_is_not_touched() {
    let (mem, app, tmux) = interrupted();
    mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done;
    let before = mem.rows.lock().unwrap()[0].clone();
    assert_eq!(app.complete_if_interrupted("000001").unwrap(), Closed::NotNeeded);
    assert_eq!(mem.rows.lock().unwrap()[0], before);
    assert_eq!(killed(&tmux), 0);
}

#[test]
fn an_open_task_that_is_not_interrupted_is_not_touched() {
    for recovery in [Recovery::None, Recovery::Resumable, Recovery::Recovering] {
        let (mem, app, tmux) = interrupted();
        mem.rows.lock().unwrap()[0].recovery = recovery;
        let before = mem.rows.lock().unwrap()[0].clone();
        assert_eq!(app.complete_if_interrupted("000001").unwrap(), Closed::NotNeeded, "{recovery:?}");
        assert_eq!(mem.rows.lock().unwrap()[0], before, "{recovery:?}");
        assert_eq!(killed(&tmux), 0, "{recovery:?}");
    }
}
