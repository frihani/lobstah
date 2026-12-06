use super::*;

pub(super) fn two(mem: &Mem, tmux: &FakeTmux) -> Tasks {
    let app = make(mem, tmux);
    app.create_task(&input("/w/a")).unwrap();
    app.create_task(&input("/w/b")).unwrap();
    app
}

pub(super) fn states(mem: &Mem) -> Vec<Lifecycle> {
    mem.rows.lock().unwrap().iter().map(|t| t.lifecycle).collect()
}

#[test]
fn done_saves_the_state_and_kills_only_that_session() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let moved = app.complete_task("000001", Force::No).unwrap();
    assert!(moved.changed);
    assert_eq!((moved.task.lifecycle, moved.task.updated_at.as_str()), (Lifecycle::Done, "2030-01-02T03:04:05Z"));
    assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Open]);
    assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a"]);
}

#[test]
fn a_repeated_done_changes_nothing_and_kills_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    app.complete_task("000001", Force::No).unwrap();
    let again = app.complete_task("000001", Force::No).unwrap();
    assert!(!again.changed);
    assert_eq!(tmux.killed.lock().unwrap().len(), 1);
}

#[test]
fn archive_works_from_open_and_done_and_repeats_quietly() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    app.complete_task("000001", Force::No).unwrap();
    assert!(app.archive_task("000001", Force::No).unwrap().changed);
    assert!(app.archive_task("000004", Force::No).unwrap().changed);
    assert!(!app.archive_task("000004", Force::No).unwrap().changed);
    assert_eq!(states(&mem), [Lifecycle::Archived, Lifecycle::Archived]);
    assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a", "lb-000001-a", "lb-000004-b"]);
}

#[test]
fn reopen_works_from_done_and_archived_and_never_kills() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    assert!(!app.reopen_task("000001").unwrap().changed);
    app.complete_task("000001", Force::No).unwrap();
    app.archive_task("000004", Force::No).unwrap();
    let kills = tmux.killed.lock().unwrap().len();
    assert!(app.reopen_task("000001").unwrap().changed);
    assert!(app.reopen_task("000004").unwrap().changed);
    assert_eq!(states(&mem), [Lifecycle::Open, Lifecycle::Open]);
    assert_eq!(tmux.killed.lock().unwrap().len(), kills);
}

#[test]
fn done_on_an_archived_task_is_an_invalid_transition_and_changes_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    app.archive_task("000001", Force::No).unwrap();
    assert_eq!(app.complete_task("000001", Force::No), Err(AppError::InvalidTransition));
    assert_eq!(states(&mem)[0], Lifecycle::Archived);
    assert_eq!(tmux.killed.lock().unwrap().len(), 1);
}

#[test]
fn lifecycle_actions_use_the_selector_errors() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let before = tmux.calls.lock().unwrap().len();
    assert_eq!(app.complete_task("zzz", Force::No), Err(AppError::NotFound));
    assert_eq!(app.archive_task("0000", Force::No), Err(AppError::Ambiguous));
    assert!(matches!(app.reopen_task(" "), Err(AppError::InvalidInput(_))));
    assert_eq!(tmux.calls.lock().unwrap().len(), before);
}

fn full(mem: &Mem, short: &str) -> String {
    let rows = mem.rows.lock().unwrap();
    rows.iter().map(|t| t.id.as_str()).find(|id| id.starts_with(short)).unwrap_or_default().to_owned()
}

#[test]
fn an_unconfirmed_delete_is_a_preview_and_touches_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    tmux.calls.lock().unwrap().clear();
    let Ok(Deleted::Preview(task)) = app.delete_task("000001", false, Force::No) else { panic!("not a preview") };
    assert_eq!(task.tmux_session.as_str(), "lb-000001-a");
    assert_eq!(mem.rows.lock().unwrap().len(), 2);
    assert!(tmux.calls.lock().unwrap().is_empty());
}

#[test]
fn a_confirmed_delete_kills_the_exact_session_and_removes_only_that_task() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    assert!(matches!(app.delete_task(&full(&mem, "000004"), true, Force::No), Ok(Deleted::Removed(_))));
    assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000004-b"]);
    let left: Vec<String> = mem.rows.lock().unwrap().iter().map(|t| t.slug.clone()).collect();
    assert_eq!(left, ["a"]);
}

#[test]
fn a_confirmed_delete_with_a_short_selector_is_refused_with_no_tmux_call_and_no_write() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    tmux.calls.lock().unwrap().clear();
    let id = mem.rows.lock().unwrap()[0].id.as_str().to_owned();
    for selector in [&id[..4], "a"] {
        assert!(matches!(app.delete_task(selector, true, Force::No), Err(AppError::InvalidInput(_))), "{selector}");
    }
    assert_eq!(mem.rows.lock().unwrap().len(), 2);
    assert!(tmux.calls.lock().unwrap().is_empty());
    assert!(matches!(app.delete_task(&id, true, Force::No), Ok(Deleted::Removed(_))));
}

#[test]
fn delete_works_when_the_session_is_already_gone() {
    let (mem, tmux) = (Mem::default(), FakeTmux { kill_fails: true, ..FakeTmux::default() });
    let app = two(&mem, &tmux);
    assert!(matches!(app.delete_task(&full(&mem, "000001"), true, Force::No), Ok(Deleted::Removed(_))));
    assert_eq!(mem.rows.lock().unwrap().len(), 1);
}

#[test]
fn delete_keeps_the_task_when_a_live_session_cannot_be_killed() {
    let mem = Mem::default();
    two(&mem, &FakeTmux::default());
    let tmux = FakeTmux { kill_fails: true, existing: vec!["lb-000001-a".to_owned()], ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    assert_eq!(app.delete_task(&full(&mem, "000001"), true, Force::No), Err(AppError::Runtime));
    assert_eq!(mem.rows.lock().unwrap().len(), 2);
}

pub(super) fn set_turn(mem: &Mem, index: usize, turn: Turn) {
    mem.rows.lock().unwrap()[index].turn = turn;
}

pub(super) fn row(mem: &Mem, index: usize) -> TaskRecord {
    mem.rows.lock().unwrap()[index].clone()
}

#[test]
fn the_fake_store_reports_not_found_for_a_missing_delete() {
    assert_eq!(Mem::default().delete(&unknown_task()), Err(AppError::NotFound));
}

#[test]
fn done_and_archive_on_a_working_task_are_refused_without_force() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    set_turn(&mem, 0, Turn::Working);
    assert_eq!(app.complete_task("000001", Force::No), Err(AppError::Working));
    assert_eq!(app.archive_task("000001", Force::No), Err(AppError::Working));
    assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Open);
    assert!(tmux.killed.lock().unwrap().is_empty());
}

#[test]
fn done_and_archive_on_a_working_task_run_with_force() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    set_turn(&mem, 0, Turn::Working);
    set_turn(&mem, 1, Turn::Working);
    assert!(app.complete_task("000001", Force::Yes).unwrap().changed);
    assert!(app.archive_task("000004", Force::Yes).unwrap().changed);
    assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Archived]);
    assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a", "lb-000004-b"]);
}

#[test]
fn a_task_that_is_not_working_needs_no_force() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    for turn in [Turn::New, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error] {
        set_turn(&mem, 0, turn);
        assert!(matches!(app.delete_task("000001", false, Force::No), Ok(Deleted::Preview(_))), "{turn}");
    }
    set_turn(&mem, 0, Turn::Waiting);
    assert!(app.complete_task("000001", Force::No).unwrap().changed);
}

#[test]
fn a_confirmed_delete_of_a_working_task_needs_force_and_a_preview_does_not() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    set_turn(&mem, 0, Turn::Working);
    assert!(matches!(app.delete_task("000001", false, Force::No), Ok(Deleted::Preview(_))));
    assert_eq!(app.delete_task(&full(&mem, "000001"), true, Force::No), Err(AppError::Working));
    assert_eq!((mem.rows.lock().unwrap().len(), tmux.killed.lock().unwrap().len()), (2, 0));
    assert!(matches!(app.delete_task(&full(&mem, "000001"), true, Force::Yes), Ok(Deleted::Removed(_))));
    assert_eq!(mem.rows.lock().unwrap().len(), 1);
}

#[test]
fn done_and_archive_set_the_runtime_to_none_and_reopen_keeps_it() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    assert_eq!(row(&mem, 0).runtime, Runtime::Starting);
    assert_eq!(app.complete_task("000001", Force::No).unwrap().task.runtime, Runtime::None);
    assert_eq!(app.archive_task("000004", Force::No).unwrap().task.runtime, Runtime::None);
    assert_eq!((row(&mem, 0).runtime, row(&mem, 1).runtime), (Runtime::None, Runtime::None));
    assert_eq!(app.reopen_task("000001").unwrap().task.runtime, Runtime::None);
    assert_eq!(row(&mem, 0).runtime, Runtime::None);
}

#[test]
fn a_failed_kill_still_saves_the_state_and_succeeds() {
    let mem = Mem::default();
    two(&mem, &FakeTmux::default());
    let tmux = FakeTmux { kill_fails: true, ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    assert!(app.complete_task("000001", Force::No).unwrap().changed);
    assert!(app.archive_task("000004", Force::No).unwrap().changed);
    assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Archived]);
    assert_eq!((row(&mem, 0).runtime, row(&mem, 1).runtime), (Runtime::None, Runtime::None));
    assert_eq!(tmux.killed.lock().unwrap().len(), 2);
}

#[test]
fn a_stored_name_that_fails_the_name_check_makes_no_tmux_call() {
    let mem = Mem::default();
    two(&mem, &FakeTmux::default());
    let tmux = FakeTmux { reject_names: true, ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    assert!(app.complete_task("000001", Force::No).unwrap().changed);
    assert!(app.archive_task("000004", Force::No).unwrap().changed);
    assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Archived]);
    assert!(matches!(app.delete_task(&full(&mem, "000001"), true, Force::No), Err(AppError::InvalidInput(_))));
    assert_eq!(mem.rows.lock().unwrap().len(), 2);
    assert!(tmux.calls.lock().unwrap().is_empty());
}

#[test]
fn lifecycle_actions_on_different_tasks_never_overlap() {
    let mem = Mem::default();
    two(&mem, &FakeTmux::default());
    let tmux = FakeTmux { kill_delay: std::time::Duration::from_millis(150), ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    std::thread::scope(|s| {
        s.spawn(|| app.complete_task("000001", Force::No));
        s.spawn(|| app.archive_task("000004", Force::No));
    });
    assert_eq!(tmux.killed.lock().unwrap().len(), 2);
    assert_eq!(tmux.max_in_flight.load(Ordering::SeqCst), 1, "two actions ran at the same time");
}
