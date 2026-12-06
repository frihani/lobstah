use super::*;

pub(super) const NAME: &str = "lb-000001-p";

/// One task in `mem` with the given states. Returns its runtime id.
pub(super) fn seed(mem: &Mem, runtime: Runtime, turn: Turn) -> RuntimeId {
    make(mem, &FakeTmux::default()).create_task(&input("/w/p")).unwrap();
    mem.rows.lock().unwrap()[0].runtime = runtime;
    mem.rows.lock().unwrap()[0].turn = turn;
    mem.rows.lock().unwrap()[0].runtime_id.clone().unwrap()
}

pub(super) fn with_sessions(mem: &Mem, existing: &[&str]) -> (Tasks, FakeTmux) {
    let tmux = FakeTmux { existing: existing.iter().map(|s| (*s).to_owned()).collect(), ..FakeTmux::default() };
    (make(mem, &tmux), tmux)
}

pub(super) fn nothing_started_or_killed(tmux: &FakeTmux) -> bool {
    tmux.created.lock().unwrap().is_empty() && tmux.killed.lock().unwrap().is_empty()
}

#[test]
fn attach_returns_a_live_session_and_starts_nothing() {
    let mem = Mem::default();
    let old = seed(&mem, Runtime::Live, Turn::Waiting);
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    let got = app.attach_task("000001", false).unwrap();
    assert_eq!((got.runtime_id, got.resumed), (old, false));
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn attach_never_kills_a_starting_or_live_session() {
    for runtime in [Runtime::Starting, Runtime::Live] {
        let mem = Mem::default();
        seed(&mem, runtime, Turn::New);
        let (app, tmux) = with_sessions(&mem, &[NAME]);
        assert!(!app.attach_task("000001", false).unwrap().resumed, "{runtime}");
        assert!(nothing_started_or_killed(&tmux), "{runtime}");
    }
}

#[test]
fn attach_resumes_with_resume_once_claude_started_and_keeps_the_turn() {
    let mem = Mem::default();
    let old = seed(&mem, Runtime::Paused, Turn::Waiting);
    mem.rows.lock().unwrap()[0].claude_started = true;
    let (app, tmux) = with_sessions(&mem, &[]);
    let got = app.attach_task("000001", false).unwrap();
    assert!(got.resumed);
    assert_ne!(got.runtime_id, old);
    let spec = tmux.created.lock().unwrap()[0].clone();
    let at = spec.command.iter().position(|w| w == "--resume").unwrap();
    assert_eq!(spec.command[at + 1], row(&mem, 0).claude_session_id.as_str());
    assert!(!spec.command.iter().any(|w| w == "--session-id"));
    assert!(spec.env.contains(&("LOBSTAH_RUNTIME_ID".to_owned(), got.runtime_id.to_string())));
    let after = row(&mem, 0);
    assert_eq!((after.runtime, after.turn, after.runtime_id), (Runtime::Starting, Turn::Waiting, Some(got.runtime_id)));
    assert!(tmux.killed.lock().unwrap().is_empty());
}

#[test]
fn attach_uses_the_session_id_flag_when_claude_never_started() {
    let mem = Mem::default();
    seed(&mem, Runtime::Paused, Turn::New);
    let (app, tmux) = with_sessions(&mem, &[]);
    app.attach_task("000001", false).unwrap();
    let spec = tmux.created.lock().unwrap()[0].clone();
    assert!(spec.command.iter().any(|w| w == "--session-id"));
    assert!(!spec.command.iter().any(|w| w == "--resume"));
}

#[test]
fn attach_replaces_a_stale_session_by_its_exact_name() {
    let mem = Mem::default();
    seed(&mem, Runtime::Paused, Turn::Waiting);
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    assert!(app.attach_task("000001", false).unwrap().resumed);
    assert_eq!(*tmux.calls.lock().unwrap(), [format!("has:{NAME}"), format!("kill:{NAME}"), format!("create:{NAME}")]);
}

#[test]
fn a_recorded_live_runtime_whose_session_is_gone_resumes_without_a_kill() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Waiting);
    let (app, tmux) = with_sessions(&mem, &[]);
    assert!(app.attach_task("000001", false).unwrap().resumed);
    assert_eq!(*tmux.calls.lock().unwrap(), [format!("has:{NAME}"), format!("create:{NAME}")]);
}

#[test]
fn attach_refuses_a_done_task_without_reopen_and_resumes_it_with_reopen() {
    let mem = Mem::default();
    seed(&mem, Runtime::None, Turn::Waiting);
    mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done;
    let (app, tmux) = with_sessions(&mem, &[]);
    assert_eq!(app.attach_task("000001", false), Err(AppError::TaskDone));
    assert!(tmux.calls.lock().unwrap().is_empty());
    assert!(app.attach_task("000001", true).unwrap().resumed);
    assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Open);
}

#[test]
fn attach_with_reopen_leaves_a_done_task_done_when_tmux_fails() {
    let mem = Mem::default();
    seed(&mem, Runtime::None, Turn::Waiting);
    mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done;
    let tmux = FakeTmux { reject_names: true, ..FakeTmux::default() };
    assert!(make(&mem, &tmux).attach_task("000001", true).is_err());
    assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Done);
}

#[test]
fn attach_refuses_interrupted_work_and_changes_nothing() {
    let mem = Mem::default();
    seed(&mem, Runtime::Interrupted, Turn::Working);
    mem.rows.lock().unwrap()[0].recovery = Recovery::InterruptedWork;
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    assert_eq!(app.attach_task("000001", false), Err(AppError::RecoveryRequired));
    assert!(tmux.calls.lock().unwrap().is_empty());
    assert_eq!(row(&mem, 0).runtime, Runtime::Interrupted);
}

#[test]
fn a_tmux_failure_fails_attach_and_kills_nothing() {
    let mem = Mem::default();
    seed(&mem, Runtime::Paused, Turn::Waiting);
    let tmux = FakeTmux { reject_names: true, ..FakeTmux::default() };
    assert!(make(&mem, &tmux).attach_task("000001", false).is_err());
    assert!(nothing_started_or_killed(&tmux));
    assert_eq!(row(&mem, 0).runtime, Runtime::Paused);
}

#[test]
fn a_late_exit_report_from_a_replaced_runtime_changes_nothing() {
    let mem = Mem::default();
    let old = seed(&mem, Runtime::Paused, Turn::Waiting);
    let (app, _) = with_sessions(&mem, &[]);
    app.attach_task("000001", false).unwrap();
    let id = row(&mem, 0).id;
    assert_eq!(app.runtime_exited(&id, &old, ExitStatus::Failure), Err(AppError::NotFound));
    assert_eq!(row(&mem, 0).runtime, Runtime::Starting);
}

#[test]
fn runtime_started_marks_claude_started_for_the_current_runtime_only() {
    let mem = Mem::default();
    let current = seed(&mem, Runtime::Starting, Turn::New);
    let (app, _) = with_sessions(&mem, &[]);
    let id = row(&mem, 0).id;
    assert_eq!(app.runtime_started(&id, &unknown_runtime()), Err(AppError::NotFound));
    assert!(!row(&mem, 0).claude_started);
    app.runtime_started(&id, &current).unwrap();
    assert!(row(&mem, 0).claude_started);
}

#[test]
fn the_boot_check_keeps_a_live_session_and_classifies_a_lost_one() {
    let mem = Mem::default();
    drop(two(&mem, &FakeTmux::default()));
    for (index, turn) in [(0, Turn::Working), (1, Turn::Waiting)] {
        mem.rows.lock().unwrap()[index].runtime = Runtime::Live;
        mem.rows.lock().unwrap()[index].turn = turn;
    }
    let (kept, lost) = (row(&mem, 1).tmux_session.to_string(), row(&mem, 0).tmux_session.to_string());
    let (app, tmux) = with_sessions(&mem, &[kept.as_str()]);
    app.reconcile_boot();
    let (a, b) = (row(&mem, 0), row(&mem, 1));
    assert_eq!((a.runtime, a.recovery), (Runtime::Interrupted, Recovery::InterruptedWork));
    assert_eq!((b.runtime, b.recovery), (Runtime::Live, Recovery::None));
    assert_eq!(*tmux.calls.lock().unwrap(), [format!("has:{lost}"), format!("has:{kept}")]);
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn the_boot_check_pauses_a_lost_idle_task_as_resumable() {
    let mem = Mem::default();
    seed(&mem, Runtime::Starting, Turn::New);
    let (app, _) = with_sessions(&mem, &[]);
    app.reconcile_boot();
    assert_eq!((row(&mem, 0).runtime, row(&mem, 0).recovery), (Runtime::Paused, Recovery::Resumable));
}

#[test]
fn the_boot_check_changes_nothing_when_tmux_cannot_run() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let tmux = FakeTmux { reject_names: true, ..FakeTmux::default() };
    make(&mem, &tmux).reconcile_boot();
    assert_eq!((row(&mem, 0).runtime, row(&mem, 0).recovery), (Runtime::Live, Recovery::None));
}

#[test]
fn a_resume_reuses_the_options_and_never_the_first_prompt() {
    for (given, resumed) in [
        (vec!["--model", "opus", "do X"], vec!["--model", "opus"]),
        (vec!["do X"], vec![]),
        (vec!["--verbose"], vec!["--verbose"]),
    ] {
        let mem = Mem::default();
        seed(&mem, Runtime::Paused, Turn::Waiting);
        mem.rows.lock().unwrap()[0].launch_args = given.iter().map(|a| (*a).to_owned()).collect();
        let (app, tmux) = with_sessions(&mem, &[]);
        app.attach_task("000001", false).unwrap();
        let spec = tmux.created.lock().unwrap()[0].clone();
        let tail: Vec<String> = spec.command.iter().skip_while(|a| *a != "--settings").skip(2).cloned().collect();
        assert_eq!(tail, resumed, "{given:?}");
        assert_eq!(mem.rows.lock().unwrap()[0].launch_args.len(), given.len());
    }
}
