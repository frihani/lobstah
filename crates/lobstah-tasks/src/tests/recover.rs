use super::attach::*;
use super::*;

fn interrupted(mem: &Mem) {
    seed(mem, Runtime::Interrupted, Turn::Working);
    let mut rows = mem.rows.lock().unwrap(); // no-mut: edited in place
    rows[0].recovery = Recovery::InterruptedWork;
    rows[0].claude_started = true;
}

fn created(tmux: &FakeTmux) -> Vec<SessionSpec> {
    tmux.created.lock().unwrap().clone()
}

#[test]
fn recover_resumes_the_session_replays_launch_args_and_sets_recovering() {
    let mem = Mem::default();
    interrupted(&mem);
    let (app, tmux) = with_sessions(&mem, &[]);
    let got = app.recover_task("000001", RecoverAction::Recover).unwrap();
    assert!(matches!(got, Recovered::Session(ref a) if a.resumed));
    let command = created(&tmux).remove(0).command;
    let sid = row(&mem, 0).claude_session_id;
    assert!(command.windows(2).any(|w| w[0] == "--resume" && w[1] == sid.as_str()), "{command:?}");
    assert!(!command.iter().any(|w| w == "--session-id"), "{command:?}");
    assert_eq!(command.last().map(String::as_str), Some("--x"));
    let after = row(&mem, 0);
    assert_eq!((after.runtime, after.recovery), (Runtime::Starting, Recovery::Recovering));
}

#[test]
fn a_later_attach_returns_the_session_and_starts_nothing() {
    let mem = Mem::default();
    interrupted(&mem);
    let (app, _) = with_sessions(&mem, &[]);
    app.recover_task("000001", RecoverAction::Recover).unwrap();
    let (again, tmux) = with_sessions(&mem, &[NAME]);
    assert!(!again.attach_task("000001", false).unwrap().resumed);
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn attach_replays_launch_args_after_a_stop_and_after_a_lost_session() {
    for runtime in [Runtime::Paused, Runtime::Live] {
        let mem = Mem::default();
        seed(&mem, runtime, Turn::Waiting);
        mem.rows.lock().unwrap()[0].claude_started = true;
        let (app, tmux) = with_sessions(&mem, &[]);
        assert!(app.attach_task("000001", false).unwrap().resumed, "{runtime}");
        assert_eq!(created(&tmux)[0].command.last().map(String::as_str), Some("--x"), "{runtime}");
    }
}

#[test]
fn a_report_changes_nothing_and_starts_nothing() {
    let mem = Mem::default();
    interrupted(&mem);
    let before = row(&mem, 0);
    let (app, tmux) = with_sessions(&mem, &[]);
    assert_eq!(app.recover_task("000001", RecoverAction::Report).unwrap(), Recovered::Report(Box::new(before.clone())));
    assert_eq!(row(&mem, 0), before);
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn leave_does_not_clear_interrupted_work() {
    let mem = Mem::default();
    interrupted(&mem);
    let before = row(&mem, 0);
    let (app, tmux) = with_sessions(&mem, &[]);
    assert_eq!(app.recover_task("000001", RecoverAction::Leave).unwrap(), Recovered::Left);
    assert_eq!(row(&mem, 0), before);
    assert_eq!(app.attach_task("000001", false), Err(AppError::RecoveryRequired));
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn an_unknown_selector_is_not_found_for_every_action() {
    let mem = Mem::default();
    interrupted(&mem);
    let (app, _) = with_sessions(&mem, &[]);
    for action in [RecoverAction::Report, RecoverAction::Recover, RecoverAction::Leave] {
        assert_eq!(app.recover_task("nope", action), Err(AppError::NotFound), "{action:?}");
    }
}

#[test]
fn a_done_task_is_refused_and_nothing_starts() {
    let mem = Mem::default();
    seed(&mem, Runtime::None, Turn::Waiting);
    mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done;
    let (app, tmux) = with_sessions(&mem, &[]);
    assert_eq!(app.recover_task("000001", RecoverAction::Recover), Err(AppError::TaskDone));
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn a_stopped_task_resumes_and_keeps_recovery_none() {
    let mem = Mem::default();
    seed(&mem, Runtime::Paused, Turn::Waiting);
    mem.rows.lock().unwrap()[0].claude_started = true;
    let (app, tmux) = with_sessions(&mem, &[]);
    app.recover_task("000001", RecoverAction::Recover).unwrap();
    assert_eq!(created(&tmux).len(), 1);
    let after = row(&mem, 0);
    assert_eq!((after.runtime, after.recovery), (Runtime::Starting, Recovery::None));
}

#[test]
fn recover_never_kills_or_relaunches_a_starting_or_live_session() {
    for runtime in [Runtime::Starting, Runtime::Live] {
        let mem = Mem::default();
        seed(&mem, runtime, Turn::Waiting);
        let (app, tmux) = with_sessions(&mem, &[NAME]);
        let got = app.recover_task("000001", RecoverAction::Recover).unwrap();
        assert!(matches!(got, Recovered::Session(ref a) if !a.resumed), "{runtime}");
        assert!(nothing_started_or_killed(&tmux), "{runtime}");
    }
}

#[test]
fn recover_kills_a_stale_session_of_the_exact_name_once() {
    let mem = Mem::default();
    interrupted(&mem);
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    app.recover_task("000001", RecoverAction::Recover).unwrap();
    assert_eq!(*tmux.killed.lock().unwrap(), [NAME]);
    assert_eq!(created(&tmux).len(), 1);
}

#[test]
fn a_tmux_error_changes_no_state() {
    let mem = Mem::default();
    interrupted(&mem);
    let before = row(&mem, 0);
    for tmux in [FakeTmux { fail: true, ..FakeTmux::default() }, FakeTmux { reject_names: true, ..FakeTmux::default() }]
    {
        let app = make(&mem, &tmux);
        assert!(app.recover_task("000001", RecoverAction::Recover).is_err());
        assert_eq!(row(&mem, 0), before);
    }
}

#[test]
fn a_stored_launch_argument_with_a_hash_is_refused_before_anything_starts() {
    let mem = Mem::default();
    interrupted(&mem);
    mem.rows.lock().unwrap()[0].launch_args = vec!["--name=#bad".to_owned()];
    let (app, tmux) = with_sessions(&mem, &[]);
    assert!(matches!(app.recover_task("000001", RecoverAction::Recover), Err(AppError::InvalidInput(_))));
    assert!(nothing_started_or_killed(&tmux));
}

#[test]
fn a_hash_in_the_stored_first_prompt_does_not_block_a_resume() {
    let mem = Mem::default();
    interrupted(&mem);
    mem.rows.lock().unwrap()[0].launch_args = vec!["--".to_owned(), "fix #12".to_owned()];
    let (app, _) = with_sessions(&mem, &[]);
    assert!(app.recover_task("000001", RecoverAction::Recover).is_ok());
}

#[test]
fn the_summary_lists_interrupted_tasks_only() {
    let mem = Mem::default();
    interrupted(&mem);
    let (app, _) = with_sessions(&mem, &[]);
    app.create_task(&input("/w/other")).unwrap();
    let Recovered::Summary(list) = app.recover_task("", RecoverAction::Report).unwrap() else { return };
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].recovery, Recovery::InterruptedWork);
}

#[test]
fn recover_waits_for_the_service_lock() {
    let mem = Mem::default();
    interrupted(&mem);
    let (app, tmux) = with_sessions(&mem, &[]);
    let held = app.changing.lock().unwrap();
    std::thread::scope(|s| {
        let worker = s.spawn(|| app.recover_task("000001", RecoverAction::Recover));
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(tmux.calls.lock().unwrap().is_empty(), "recover ran without the lock");
        drop(held);
        assert!(worker.join().unwrap().is_ok());
    });
    assert!(!tmux.calls.lock().unwrap().is_empty());
}

#[test]
fn recovering_ends_when_claude_reports_session_start() {
    let mem = Mem::default();
    interrupted(&mem);
    let (app, _) = with_sessions(&mem, &[]);
    app.recover_task("000001", RecoverAction::Recover).unwrap();
    let event = HookEvent {
        name: "SessionStart".to_owned(),
        session_id: Some(row(&mem, 0).claude_session_id),
        prompt: None,
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&row(&mem, 0).id), None, &event).unwrap();
    let after = row(&mem, 0);
    assert_eq!((after.runtime, after.recovery), (Runtime::Live, Recovery::None));
}

fn send(mem: &Mem, app: &Tasks, name: &str) {
    let event = HookEvent {
        name: name.to_owned(),
        session_id: Some(row(mem, 0).claude_session_id),
        prompt: Some("go".to_owned()),
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&row(mem, 0).id), None, &event).unwrap();
}

#[test]
fn a_resumed_session_turns_a_cut_off_turn_into_waiting() {
    for turn in [Turn::Working, Turn::Question, Turn::Permission] {
        let mem = Mem::default();
        interrupted(&mem);
        mem.rows.lock().unwrap()[0].turn = turn;
        let (app, _) = with_sessions(&mem, &[]);
        app.recover_task("000001", RecoverAction::Recover).unwrap();
        assert_eq!(row(&mem, 0).turn, turn, "the turn stays until the session reports");
        send(&mem, &app, "SessionStart");
        assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::Live, Turn::Waiting), "{turn}");
    }
}

#[test]
fn a_resumed_session_keeps_a_new_waiting_or_error_turn() {
    for turn in [Turn::New, Turn::Waiting, Turn::Error] {
        let mem = Mem::default();
        interrupted(&mem);
        mem.rows.lock().unwrap()[0].turn = turn;
        let (app, _) = with_sessions(&mem, &[]);
        app.recover_task("000001", RecoverAction::Recover).unwrap();
        send(&mem, &app, "SessionStart");
        assert_eq!(row(&mem, 0).turn, turn, "{turn}");
    }
}

#[test]
fn after_a_resume_a_prompt_sets_working_and_stop_sets_waiting() {
    let mem = Mem::default();
    interrupted(&mem);
    let (app, _) = with_sessions(&mem, &[]);
    app.recover_task("000001", RecoverAction::Recover).unwrap();
    send(&mem, &app, "SessionStart");
    send(&mem, &app, "UserPromptSubmit");
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    send(&mem, &app, "Stop");
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
}
