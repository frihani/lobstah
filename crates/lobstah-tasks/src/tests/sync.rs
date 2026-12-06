use super::attach::{NAME, nothing_started_or_killed, seed};
use super::*;
use crate::sync::{Fix, contradiction, has_live_session, tier2};

fn live(name: &str, runtime: Option<&str>, task: Option<&str>) -> LiveSession {
    LiveSession { name: name.to_owned(), runtime_id: runtime.map(str::to_owned), task_id: task.map(str::to_owned) }
}

fn row(mem: &Mem) -> TaskRecord {
    mem.rows.lock().unwrap()[0].clone()
}

fn app_with(mem: &Mem, listed: Vec<LiveSession>) -> (Tasks, FakeTmux) {
    let tmux = FakeTmux { listed, ..FakeTmux::default() };
    (make(mem, &tmux), tmux)
}

#[test]
fn rule_4_only_an_open_task_with_a_starting_or_live_runtime_applies() {
    for (lifecycle, runtime, applies) in [
        (Lifecycle::Open, Runtime::Starting, true),
        (Lifecycle::Open, Runtime::Live, true),
        (Lifecycle::Open, Runtime::Paused, false),
        (Lifecycle::Open, Runtime::Interrupted, false),
        (Lifecycle::Open, Runtime::None, false),
        (Lifecycle::Done, Runtime::Live, false),
        (Lifecycle::Archived, Runtime::Live, false),
    ] {
        let mem = Mem::default();
        seed(&mem, runtime, Turn::Waiting);
        mem.rows.lock().unwrap()[0].lifecycle = lifecycle;
        assert_eq!(tier2(&row(&mem), &[]).is_some(), applies, "{lifecycle:?} {runtime}");
    }
}

#[test]
fn rule_5_a_live_session_matches_by_name_and_runtime_id_or_by_name_with_no_id() {
    let mem = Mem::default();
    let id = seed(&mem, Runtime::Live, Turn::Waiting);
    let task = row(&mem);
    assert!(has_live_session(&task, &[live(NAME, Some(id.as_str()), None)]));
    assert!(has_live_session(&task, &[live(NAME, None, None)]));
    assert!(!has_live_session(&task, &[live(NAME, Some("other"), None)]));
    assert!(!has_live_session(&task, &[live("lb-000009-z", Some(id.as_str()), None)]));
    assert!(!has_live_session(&task, &[]));
}

#[test]
fn rule_6_and_7_the_class_follows_boot_recovery_and_a_cut_off_turn_is_stuck() {
    for (turn, runtime, recovery, stuck) in [
        (Turn::Working, Runtime::Interrupted, Recovery::InterruptedWork, true),
        (Turn::Question, Runtime::Interrupted, Recovery::InterruptedWork, true),
        (Turn::Permission, Runtime::Interrupted, Recovery::InterruptedWork, true),
        (Turn::Waiting, Runtime::Paused, Recovery::Resumable, false),
        (Turn::New, Runtime::Paused, Recovery::Resumable, false),
        (Turn::Error, Runtime::Paused, Recovery::Resumable, false),
    ] {
        let mem = Mem::default();
        seed(&mem, Runtime::Live, turn);
        assert_eq!(tier2(&row(&mem), &[]), Some(Fix { runtime, recovery, stuck }), "{turn}");
    }
}

#[test]
fn rule_11_a_done_task_with_a_tagged_or_untagged_session_is_reported() {
    let mem = Mem::default();
    seed(&mem, Runtime::None, Turn::Waiting);
    let id = row(&mem).id.to_string();
    for lifecycle in [Lifecycle::Done, Lifecycle::Archived] {
        mem.rows.lock().unwrap()[0].lifecycle = lifecycle;
        let task = row(&mem);
        let text = contradiction(&task, &[live("any", None, Some(&id))]).unwrap();
        assert!(text.contains("lobstah reopen 000001"), "{text}");
        assert!(contradiction(&task, &[live(NAME, None, None)]).is_some());
        assert!(contradiction(&task, &[live(NAME, None, Some("another-task"))]).is_none());
        assert!(contradiction(&task, &[live("other", None, None)]).is_none());
        assert!(contradiction(&task, &[]).is_none());
    }
    mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Open;
    assert!(contradiction(&row(&mem), &[live(NAME, None, Some(&id))]).is_none());
}

#[test]
fn a_dead_working_task_is_marked_interrupted_with_an_error_turn() {
    let mem = Mem::default();
    let id = seed(&mem, Runtime::Live, Turn::Working);
    let (app, tmux) = app_with(&mem, vec![]);
    let report = app.sync(false).unwrap();
    let task = row(&mem);
    assert_eq!(
        (task.runtime, task.recovery, task.turn),
        (Runtime::Interrupted, Recovery::InterruptedWork, Turn::Error)
    );
    assert_eq!(task.runtime_id, Some(id));
    assert_eq!(report.interrupted.len(), 1);
    assert_eq!(report.interrupted[0].turn, Turn::Error);
    assert!(nothing_started_or_killed(&tmux));
    assert_eq!(tmux.calls.lock().unwrap().as_slice(), ["list"]);
}

#[test]
fn a_dead_idle_task_is_paused_and_resumable_and_keeps_its_turn() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Waiting);
    let (app, _) = app_with(&mem, vec![]);
    assert_eq!(app.sync(false).unwrap().interrupted.len(), 1);
    let task = row(&mem);
    assert_eq!((task.runtime, task.recovery, task.turn), (Runtime::Paused, Recovery::Resumable, Turn::Waiting));
}

#[test]
fn rule_14_a_dry_run_reports_the_view_before_and_changes_nothing() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let before = row(&mem);
    let (app, tmux) = app_with(&mem, vec![]);
    let report = app.sync(true).unwrap();
    assert_eq!(row(&mem), before);
    assert_eq!(report.interrupted, vec![before]);
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn a_healthy_task_and_a_second_pass_report_nothing() {
    let mem = Mem::default();
    let id = seed(&mem, Runtime::Live, Turn::Working);
    let (app, _) = app_with(&mem, vec![live(NAME, Some(id.as_str()), None)]);
    let report = app.sync(false).unwrap();
    assert!(report.interrupted.is_empty() && report.contradictions.is_empty());
    assert_eq!(row(&mem).turn, Turn::Working);
    let (app, _) = app_with(&mem, vec![]);
    assert_eq!(app.sync(false).unwrap().interrupted.len(), 1);
    assert!(app.sync(false).unwrap().interrupted.is_empty());
}

#[test]
fn rule_2_a_failed_list_is_an_error_and_changes_nothing() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let before = row(&mem);
    let tmux = FakeTmux { list_fails: true, ..FakeTmux::default() };
    assert_eq!(make(&mem, &tmux).sync(false).unwrap_err(), AppError::Runtime);
    assert_eq!(row(&mem), before);
}

#[test]
fn rule_15_a_failed_runtime_write_skips_that_task_and_is_listed() {
    let setup = Mem::default();
    make(&setup, &FakeTmux::default()).create_task(&input("/w/p")).unwrap();
    make(&setup, &FakeTmux::default()).create_task(&input("/w/p")).unwrap();
    let (first, second) = {
        let rows = setup.rows.lock().unwrap();
        (rows[0].id.clone(), rows[1].id.clone())
    };
    for row in setup.rows.lock().unwrap().iter_mut() {
        row.runtime = Runtime::Live;
        row.turn = Turn::Waiting;
    }
    let mem = Mem { fail_set_runtime_for: Some(first.clone()), rows: Arc::clone(&setup.rows), ..Mem::default() };
    let (app, _) = app_with(&mem, vec![]);
    let report = app.sync(false).unwrap();
    let listed: Vec<_> = report.interrupted.iter().map(|t| t.id.clone()).collect();
    assert_eq!(listed, vec![second.clone()]);
    assert_eq!(report.runtime_failed, vec!["000001".to_owned()]);
    assert!(report.turn_failed.is_empty());
    let rows = mem.rows.lock().unwrap();
    assert_eq!(rows.iter().find(|t| t.id == first).unwrap().runtime, Runtime::Live);
    assert_eq!(rows.iter().find(|t| t.id == second).unwrap().runtime, Runtime::Paused);
}

#[test]
fn rule_19_a_failed_turn_write_keeps_the_runtime_and_reports_the_task() {
    let mem = Mem { fail_set_states: true, ..Mem::default() };
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, _) = app_with(&mem, vec![]);
    let report = app.sync(false).unwrap();
    let task = row(&mem);
    assert_eq!((task.runtime, task.recovery), (Runtime::Interrupted, Recovery::InterruptedWork));
    assert_eq!(task.turn, Turn::Working);
    assert_eq!(report.interrupted.len(), 1);
    assert_eq!(report.turn_failed, vec!["000001".to_owned()]);
    assert!(report.runtime_failed.is_empty());
}
