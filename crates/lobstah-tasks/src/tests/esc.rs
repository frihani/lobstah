use super::attach::{NAME, nothing_started_or_killed, seed, with_sessions};
use super::*;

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
        assert!(matches!(app.esc_task("000001", false).unwrap(), EscOutcome::Idle(_)), "{turn:?}");
        assert!(keys(&tmux).is_empty() && nothing_started_or_killed(&tmux));
        assert_eq!(task(&mem), before);
    }
}

fn event(app: &Tasks, mem: &Mem, name: &str) {
    let e = HookEvent {
        name: name.to_owned(),
        session_id: Some(task(mem).claude_session_id),
        prompt: None,
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&task(mem).id), None, &e).unwrap();
}

#[test]
fn esc_sets_waiting_at_once_with_one_key_and_no_kill_or_create() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    let out = app.esc_task("000001", false).unwrap();
    assert!(matches!(&out, EscOutcome::Interrupted(t) if t.turn == Turn::Waiting ));
    assert_eq!(keys(&tmux), [format!("key:{NAME}:CtrlC")]);
    assert!(nothing_started_or_killed(&tmux));
    let end = task(&mem);
    assert_eq!(
        (end.turn, end.runtime, end.recovery, end.lifecycle),
        (Turn::Waiting, Runtime::Live, Recovery::None, Lifecycle::Open)
    );
}

#[test]
fn a_late_stop_hook_keeps_waiting_and_a_new_prompt_sets_working() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, _) = with_sessions(&mem, &[NAME]);
    app.esc_task("000001", false).unwrap();
    event(&app, &mem, "Stop");
    assert_eq!(task(&mem).turn, Turn::Waiting);
    event(&app, &mem, "UserPromptSubmit");
    assert_eq!(task(&mem).turn, Turn::Working);
}

#[test]
fn a_working_turn_whose_key_cannot_be_sent_changes_nothing_and_names_the_way_out() {
    let cases =
        [("no session", false, Runtime::Live), ("key fails", true, Runtime::Live), ("paused", false, Runtime::Paused)];
    for (what, fail, runtime) in cases {
        let mem = Mem::default();
        seed(&mem, runtime, Turn::Working);
        let existing = if fail { vec![NAME.to_owned()] } else { vec![] };
        let tmux = FakeTmux { existing, fail, ..FakeTmux::default() };
        let app = make(&mem, &tmux);
        let before = task(&mem);
        let Err(AppError::InvalidInput(why)) = app.esc_task("000001", false) else { panic!("{what}") };
        assert!(why.contains("lobstah esc --restart") && why.contains("lobstah attach"), "{what}: {why}");
        assert_eq!(task(&mem), before, "{what}");
        assert!(tmux.killed.lock().unwrap().is_empty() && tmux.created.lock().unwrap().is_empty(), "{what}");
    }
}

#[test]
fn restart_presses_the_key_then_kills_then_creates_under_one_lock() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, tmux) = with_sessions(&mem, &[NAME]);
    assert!(matches!(app.esc_task("000001", true).unwrap(), EscOutcome::Restarted(_)));
    let calls = tmux.calls.lock().unwrap().clone();
    let steps: Vec<&str> = calls
        .iter()
        .map(String::as_str)
        .filter(|c| c.starts_with("key:") || c.starts_with("kill:") || c.starts_with("create:"))
        .collect();
    // The fake keeps the session after the kill, so the attach step may kill the same name again.
    assert_eq!(steps[0], format!("key:{NAME}:CtrlC"));
    assert!(steps[1].starts_with("kill:"), "{steps:?}");
    assert_eq!(steps.iter().filter(|c| c.starts_with("create:")).count(), 1);
    assert!(steps.last().is_some_and(|c| c.starts_with("create:")), "{steps:?}");
    let end = task(&mem);
    assert_eq!((end.lifecycle, end.runtime, end.recovery), (Lifecycle::Open, Runtime::Starting, Recovery::None));
}

#[test]
fn restart_covers_a_hung_idle_runtime_and_a_working_turn_with_no_session() {
    for (runtime, turn, sessions) in
        [(Runtime::Live, Turn::Waiting, vec![NAME]), (Runtime::Paused, Turn::Working, vec![])]
    {
        let mem = Mem::default();
        seed(&mem, runtime, turn);
        let (app, tmux) = with_sessions(&mem, &sessions);
        assert!(matches!(app.esc_task("000001", true).unwrap(), EscOutcome::Restarted(_)), "{runtime:?}");
        assert_eq!(tmux.created.lock().unwrap().len(), 1);
        assert_eq!(keys(&tmux).len(), sessions.len());
    }
}

#[test]
fn restart_refuses_a_recovery_task_and_is_a_no_op_on_a_paused_idle_task() {
    let mem = Mem::default();
    seed(&mem, Runtime::Paused, Turn::Working);
    mem.rows.lock().unwrap()[0].recovery = Recovery::InterruptedWork;
    let (app, tmux) = with_sessions(&mem, &[]);
    let before = task(&mem);
    assert_eq!(app.esc_task("000001", true), Err(AppError::RecoveryRequired));
    assert_eq!(task(&mem), before);
    assert!(keys(&tmux).is_empty() && nothing_started_or_killed(&tmux));
    let idle = Mem::default();
    seed(&idle, Runtime::Paused, Turn::Waiting);
    let (app, tmux) = with_sessions(&idle, &[]);
    assert!(matches!(app.esc_task("000001", true).unwrap(), EscOutcome::Idle(_)));
    assert!(keys(&tmux).is_empty() && nothing_started_or_killed(&tmux));
}

#[test]
fn an_unknown_selector_is_not_found() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Working);
    let (app, _) = with_sessions(&mem, &[NAME]);
    assert_eq!(app.esc_task("zzzz", false), Err(AppError::NotFound));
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

#[test]
fn a_crash_paused_working_task_is_refused_and_unchanged() {
    let mem = Mem::default();
    seed(&mem, Runtime::Paused, Turn::Working);
    mem.rows.lock().unwrap()[0].recovery = Recovery::InterruptedWork;
    let (app, tmux) = with_sessions(&mem, &[]);
    let before = task(&mem);
    assert_eq!(app.esc_task("000001", false), Err(AppError::RecoveryRequired));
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
