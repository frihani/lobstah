use super::*;

pub(super) fn live(mem: &Mem, index: usize, turn: Turn) {
    let mut rows = mem.rows.lock().unwrap(); // no-mut: edited in place
    (rows[index].runtime, rows[index].turn) = (Runtime::Live, turn);
}

pub(super) fn exit_of(app: &Tasks, mem: &Mem, index: usize, status: ExitStatus) -> Result<(), AppError> {
    let r = row(mem, index);
    app.runtime_exited(&r.id, r.runtime_id.as_ref().unwrap(), status)
}

#[test]
fn a_clean_exit_marks_the_task_done_without_killing_anything() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    live(&mem, 0, Turn::Working);
    exit_of(&app, &mem, 0, ExitStatus::Success).unwrap();
    let end = row(&mem, 0);
    assert_eq!((end.lifecycle, end.runtime, end.turn), (Lifecycle::Done, Runtime::None, Turn::Waiting));
    assert_eq!(row(&mem, 1).runtime, Runtime::Starting);
    assert!(tmux.killed.lock().unwrap().is_empty());
}

#[test]
fn a_failing_exit_keeps_the_task_open_and_ends_the_runtime() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    live(&mem, 0, Turn::Working);
    exit_of(&app, &mem, 0, ExitStatus::Failure).unwrap();
    let end = row(&mem, 0);
    assert_eq!((end.lifecycle, end.runtime, end.turn), (Lifecycle::Open, Runtime::None, Turn::Waiting));
}

#[test]
fn a_repeated_exit_report_changes_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    exit_of(&app, &mem, 0, ExitStatus::Failure).unwrap();
    let before = row(&mem, 0);
    exit_of(&app, &mem, 0, ExitStatus::Success).unwrap();
    assert_eq!(row(&mem, 0), before);
}

#[test]
fn an_exit_report_never_overrides_a_stop_or_a_done() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    app.stop_task("000001").unwrap();
    exit_of(&app, &mem, 0, ExitStatus::Success).unwrap();
    assert_eq!((row(&mem, 0).lifecycle, row(&mem, 0).runtime), (Lifecycle::Open, Runtime::Paused));
    app.archive_task("000004", Force::No).unwrap();
    exit_of(&app, &mem, 1, ExitStatus::Success).unwrap();
    assert_eq!((row(&mem, 1).lifecycle, row(&mem, 1).runtime), (Lifecycle::Archived, Runtime::None));
}

#[test]
fn an_exit_report_with_another_runtime_id_is_not_found() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let id = row(&mem, 0).id;
    assert_eq!(app.runtime_exited(&id, &unknown_runtime(), ExitStatus::Success), Err(AppError::NotFound));
    assert_eq!(app.runtime_started(&id, &unknown_runtime()), Err(AppError::NotFound));
    let r = row(&mem, 0);
    assert_eq!(app.runtime_started(&r.id, r.runtime_id.as_ref().unwrap()), Ok(()));
}

#[test]
fn stop_pauses_the_runtime_ends_the_turn_and_kills_only_that_session() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    live(&mem, 0, Turn::Working);
    let stopped = app.stop_task("000001").unwrap();
    assert_eq!((stopped.lifecycle, stopped.runtime, stopped.turn), (Lifecycle::Open, Runtime::Paused, Turn::Waiting));
    assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::Paused, Turn::Waiting));
    assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a"]);
    assert_eq!(row(&mem, 1).runtime, Runtime::Starting);
}

#[test]
fn a_repeated_stop_succeeds_even_when_the_kill_fails() {
    let mem = Mem::default();
    two(&mem, &FakeTmux::default());
    let tmux = FakeTmux { kill_fails: true, ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    app.stop_task("000001").unwrap();
    assert_eq!(app.stop_task("000001").unwrap().runtime, Runtime::Paused);
    app.complete_task("000004", Force::No).unwrap();
    assert_eq!(app.stop_task("000004").unwrap().runtime, Runtime::None);
}

#[test]
fn a_session_is_alive_only_for_an_open_task_with_an_expected_runtime() {
    let mem = Mem::default();
    two(&mem, &FakeTmux::default());
    let tmux = FakeTmux { existing: vec!["lb-000001-a".to_owned()], ..FakeTmux::default() };
    let app = make(&mem, &tmux);
    assert!(app.session_alive(&row(&mem, 0)));
    assert!(!app.session_alive(&row(&mem, 1)));
    app.stop_task("000001").unwrap();
    assert!(!app.session_alive(&row(&mem, 0)));
}

pub(super) fn unknown_task() -> TaskId {
    TaskId::from_bytes([7; 16])
}

pub(super) fn unknown_runtime() -> RuntimeId {
    RuntimeId::from_bytes([7; 16])
}

pub(super) fn event(name: &str, session: Option<&ClaudeSessionId>) -> HookEvent {
    HookEvent { name: name.to_owned(), session_id: session.cloned(), prompt: None, reply: None, ..HookEvent::default() }
}

pub(super) fn session_of(mem: &Mem, index: usize) -> ClaudeSessionId {
    row(mem, index).claude_session_id
}

#[test]
fn session_start_makes_the_runtime_live_and_a_prompt_and_stop_move_the_turn() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let (id, sid) = (row(&mem, 0).id, session_of(&mem, 0));
    app.hook_event(Some(&id), None, &event("SessionStart", Some(&sid))).unwrap();
    assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::Live, Turn::New));
    app.hook_event(Some(&id), None, &event("UserPromptSubmit", Some(&sid))).unwrap();
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    app.hook_event(Some(&id), None, &event("Stop", Some(&sid))).unwrap();
    assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::Live, Turn::Waiting));
    assert_eq!(row(&mem, 0).updated_at, "2030-01-02T03:04:05Z");
    assert_eq!((row(&mem, 1).runtime, row(&mem, 1).turn), (Runtime::Starting, Turn::New));
}

#[test]
fn ignored_events_succeed_and_change_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let (id, sid) = (row(&mem, 0).id, session_of(&mem, 0));
    let before = row(&mem, 0);
    assert_eq!(app.hook_event(Some(&id), None, &event("UserPromptSubmit", Some(&sid))), Ok(()));
    assert_eq!(app.hook_event(Some(&id), None, &event("Stop", Some(&sid))), Ok(()));
    assert_eq!(app.hook_event(Some(&id), None, &event("PreToolUse", Some(&sid))), Ok(()));
    assert_eq!(
        app.hook_event(Some(&id), None, &event("SessionStart", Some(&ClaudeSessionId::from_bytes([9; 16])))),
        Ok(())
    );
    assert_eq!(row(&mem, 0), before);
}

#[test]
fn a_hook_for_an_unknown_task_is_not_found() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    assert_eq!(
        app.hook_event(Some(&unknown_task()), Some(&unknown_runtime()), &event("Stop", None)),
        Err(AppError::NotFound)
    );
    assert_eq!(app.hook_event(None, None, &event("Stop", None)), Err(AppError::NotFound));
}

#[test]
fn a_hook_finds_its_task_by_id_then_runtime_id_then_session_id() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let (first, second) = (row(&mem, 0), row(&mem, 1));
    app.hook_event(Some(&first.id), second.runtime_id.as_ref(), &event("SessionStart", Some(&first.claude_session_id)))
        .unwrap();
    assert_eq!((row(&mem, 0).runtime, row(&mem, 1).runtime), (Runtime::Live, Runtime::Starting));
    app.hook_event(
        Some(&unknown_task()),
        second.runtime_id.as_ref(),
        &event("SessionStart", Some(&second.claude_session_id)),
    )
    .unwrap();
    assert_eq!(row(&mem, 1).runtime, Runtime::Live);
    let third = row(&mem, 0);
    app.hook_event(
        Some(&unknown_task()),
        Some(&unknown_runtime()),
        &event("UserPromptSubmit", Some(&third.claude_session_id)),
    )
    .unwrap();
    assert_eq!(row(&mem, 0).turn, Turn::Working);
}

#[test]
fn a_hook_after_done_changes_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let (id, sid) = (row(&mem, 0).id, session_of(&mem, 0));
    app.complete_task("000001", Force::No).unwrap();
    app.hook_event(Some(&id), None, &event("SessionStart", Some(&sid))).unwrap();
    assert_eq!((row(&mem, 0).lifecycle, row(&mem, 0).runtime), (Lifecycle::Done, Runtime::None));
}

pub(super) fn stale(mem: &Mem, index: usize) {
    let mut rows = mem.rows.lock().unwrap(); // no-mut: edited in place
    (rows[index].runtime, rows[index].turn) = (Runtime::None, Turn::Working);
}

#[test]
fn a_forced_done_or_archive_ends_the_turn_so_later_actions_need_no_force() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    set_turn(&mem, 0, Turn::Working);
    set_turn(&mem, 1, Turn::Working);
    assert_eq!(app.complete_task("000001", Force::Yes).unwrap().task.turn, Turn::Waiting);
    assert!(app.archive_task("000001", Force::No).unwrap().changed);
    assert!(app.archive_task("000004", Force::Yes).unwrap().changed);
    assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::None, Turn::Waiting));
    assert_eq!((row(&mem, 1).runtime, row(&mem, 1).turn), (Runtime::None, Turn::Waiting));
}

#[test]
fn done_after_a_forced_done_and_reopen_needs_no_force() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    set_turn(&mem, 0, Turn::Working);
    app.complete_task("000001", Force::Yes).unwrap();
    app.reopen_task("000001").unwrap();
    assert!(app.complete_task("000001", Force::No).unwrap().changed);
    assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Done);
}

#[test]
fn a_stale_working_turn_without_a_runtime_never_needs_force() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    stale(&mem, 0);
    stale(&mem, 1);
    assert!(app.complete_task("000001", Force::No).unwrap().changed);
    let second = row(&mem, 1).id.as_str().to_owned();
    assert!(matches!(app.delete_task(&second, true, Force::No), Ok(Deleted::Removed(_))));
    assert_eq!(mem.rows.lock().unwrap().len(), 1);
}

#[test]
fn a_hook_event_and_done_on_one_task_end_in_one_consistent_order() {
    let mem = Mem { states_delay: std::time::Duration::from_millis(150), ..Mem::default() };
    let tmux = FakeTmux { kill_delay: std::time::Duration::from_millis(50), ..FakeTmux::default() };
    let app = two(&mem, &tmux);
    mem.rows.lock().unwrap()[0].runtime = Runtime::Live;
    set_turn(&mem, 0, Turn::Waiting);
    let (id, sid) = (row(&mem, 0).id, session_of(&mem, 0));
    std::thread::scope(|s| {
        s.spawn(|| app.hook_event(Some(&id), None, &event("UserPromptSubmit", Some(&sid))));
        std::thread::sleep(std::time::Duration::from_millis(40));
        s.spawn(|| app.complete_task("000001", Force::No));
    });
    let end = row(&mem, 0);
    let got = (end.lifecycle, end.runtime, end.turn);
    let hook_first = (Lifecycle::Open, Runtime::Live, Turn::Working);
    let done_first = (Lifecycle::Done, Runtime::None, Turn::Waiting);
    assert!(got == hook_first || got == done_first, "{got:?}");
}

fn prompt_event(app: &Tasks, mem: &Mem, index: usize, prompt: Option<&str>) -> Result<(), AppError> {
    let r = row(mem, index);
    let event = HookEvent {
        name: "UserPromptSubmit".to_owned(),
        session_id: Some(r.claude_session_id.clone()),
        prompt: prompt.map(str::to_owned),
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), r.runtime_id.as_ref(), &event)
}

#[test]
fn the_first_prompt_sets_title_and_slug_once() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let session = row(&mem, 0).tmux_session;
    prompt_event(&app, &mem, 0, Some("Fix the login bug. Then more.")).unwrap();
    let first = row(&mem, 0);
    assert_eq!((first.title.as_str(), first.slug.as_str()), ("Fix the login bug.", "fix-the-login-bug"));
    assert_eq!(first.tmux_session, session);
    prompt_event(&app, &mem, 0, Some("Something else entirely here.")).unwrap();
    assert_eq!(row(&mem, 0).title, "Fix the login bug.");
}

#[test]
fn a_rename_before_the_first_prompt_wins_and_a_missing_prompt_changes_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let before = row(&mem, 1);
    prompt_event(&app, &mem, 1, None).unwrap();
    assert_eq!((row(&mem, 1).title, row(&mem, 1).slug), (before.title, before.slug));
    app.rename_task(row(&mem, 0).id.as_str(), "Mine").unwrap();
    prompt_event(&app, &mem, 0, Some("Fix the login bug. Then more.")).unwrap();
    assert_eq!(row(&mem, 0).title, "Mine");
}

#[test]
fn a_taken_slug_gets_the_short_id() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    prompt_event(&app, &mem, 0, Some("Same words for both tasks")).unwrap();
    prompt_event(&app, &mem, 1, Some("Same words for both tasks")).unwrap();
    let (a, b) = (row(&mem, 0), row(&mem, 1));
    assert_eq!(a.slug, "same-words-for-both-tasks");
    assert_eq!(b.slug, format!("same-words-for-both-tasks-{}", b.short_id));
}

#[test]
fn a_prompt_with_no_title_keeps_the_task_provisional_for_the_next_prompt() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let before = row(&mem, 0).title;
    for blank in ["", "  \n\t ", "```\n**"] {
        prompt_event(&app, &mem, 0, Some(blank)).unwrap();
        assert_eq!(row(&mem, 0).title, before);
    }
    prompt_event(&app, &mem, 0, Some("Fix the login bug. Then more.")).unwrap();
    assert_eq!(row(&mem, 0).title, "Fix the login bug.");
}

#[test]
fn a_prompt_from_another_session_does_not_name_the_task() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    let r = row(&mem, 0);
    let event = HookEvent {
        name: "UserPromptSubmit".to_owned(),
        session_id: Some(row(&mem, 1).claude_session_id),
        prompt: Some("Fix the login bug. Then more.".to_owned()),
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &event).unwrap();
    assert_eq!(row(&mem, 0).title, r.title);
}

#[derive(Default)]
struct Seen(std::sync::Mutex<Vec<String>>);

impl crate::Notifier for Seen {
    fn surface_changed(&self, _: &TaskId, title: &str, phase: lobstah_core::channel::Phase) {
        self.0.lock().unwrap().push(format!("{phase:?} {title}"));
    }
    fn task_done(&self, _: &TaskId) {
        self.0.lock().unwrap().push("done".to_owned());
    }
}

#[test]
fn a_clean_exit_and_a_first_prompt_tell_the_topic() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let seen = std::sync::Arc::new(Seen::default());
    let app = two(&mem, &tmux).with_notifier(std::sync::Arc::clone(&seen) as std::sync::Arc<dyn crate::Notifier>);
    prompt_event(&app, &mem, 0, Some("Fix the login bug. Then more.")).unwrap();
    live(&mem, 0, Turn::Working);
    exit_of(&app, &mem, 0, ExitStatus::Success).unwrap();
    let got = seen.0.lock().unwrap().clone();
    assert_eq!(got, ["Active Fix the login bug.", "Done Fix the login bug.", "done"]);
}
