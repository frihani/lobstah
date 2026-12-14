use super::attach::{NAME, seed, with_sessions};
use super::*;

const NOW: &str = "2030-01-02T03:04:05Z";

fn task(mem: &Mem) -> TaskRecord {
    mem.rows.lock().unwrap()[0].clone()
}

fn hook(app: &Tasks, mem: &Mem, name: &str, prompt: Option<&str>, reply: Option<&str>) -> Result<(), AppError> {
    let t = task(mem);
    let event = HookEvent {
        name: name.to_owned(),
        session_id: Some(t.claude_session_id.clone()),
        prompt: prompt.map(str::to_owned),
        reply: reply.map(str::to_owned),
        ..HookEvent::default()
    };
    app.hook_event(Some(&t.id), None, &event)
}

fn rows(mem: &Mem) -> Vec<TurnRow> {
    mem.turns(&task(mem).id).unwrap()
}

fn states(mem: &Mem) -> Vec<TurnState> {
    rows(mem).iter().map(|r| r.state).collect()
}

fn working(mem: &Mem) -> Tasks {
    seed(mem, Runtime::Live, Turn::Waiting);
    let (app, _) = with_sessions(mem, &[NAME]);
    hook(&app, mem, "UserPromptSubmit", Some("first prompt"), None).unwrap();
    app
}

#[test]
fn a_prompt_opens_a_turn_and_a_stop_finishes_it_with_the_reply() {
    let mem = Mem::default();
    let app = working(&mem);
    let open = rows(&mem);
    assert_eq!(
        (open[0].state, open[0].prompt.as_str(), open[0].ended_at.clone()),
        (TurnState::InProgress, "first prompt", None)
    );
    hook(&app, &mem, "Stop", None, Some("the reply")).unwrap();
    let done = rows(&mem);
    assert_eq!((done.len(), done[0].state, done[0].reply.as_str()), (1, TurnState::Completed, "the reply"));
    assert_eq!((done[0].started_at.as_str(), done[0].ended_at.as_deref()), (NOW, Some(NOW)));
    assert_eq!(app.finished_turns(&task(&mem).id), Ok(1));
}

#[test]
fn a_stop_without_a_reply_still_finishes_the_turn() {
    let mem = Mem::default();
    let app = working(&mem);
    hook(&app, &mem, "Stop", None, None).unwrap();
    assert_eq!((states(&mem), rows(&mem)[0].reply.clone()), (vec![TurnState::Completed], String::new()));
}

#[test]
fn a_stop_with_no_open_turn_adds_nothing() {
    let mem = Mem::default();
    let app = working(&mem);
    hook(&app, &mem, "Stop", None, Some("r")).unwrap();
    hook(&app, &mem, "Stop", None, Some("again")).unwrap();
    assert_eq!(states(&mem), [TurnState::Completed]);
    assert_eq!(rows(&mem)[0].reply, "r");
}

#[test]
fn a_new_prompt_closes_the_open_turn_as_cut_off_first() {
    let mem = Mem::default();
    let app = working(&mem);
    hook(&app, &mem, "UserPromptSubmit", Some("second"), None).unwrap();
    assert_eq!(states(&mem), [TurnState::Interrupted, TurnState::InProgress]);
    assert_eq!((rows(&mem)[0].reply.as_str(), rows(&mem)[0].ended_at.is_some()), ("", true));
}

#[test]
fn an_empty_prompt_and_an_unknown_task_record_nothing() {
    let mem = Mem::default();
    let app = working(&mem);
    hook(&app, &mem, "UserPromptSubmit", Some("  \n"), None).unwrap();
    assert_eq!(states(&mem), [TurnState::InProgress]);
    let stray = HookEvent { name: "Stop".to_owned(), reply: Some("x".to_owned()), ..HookEvent::default() };
    assert_eq!(app.hook_event(Some(&unknown_task()), None, &stray), Err(AppError::NotFound));
    assert_eq!(states(&mem), [TurnState::InProgress]);
}

#[test]
fn a_stop_without_the_own_session_stores_no_reply_and_cuts_the_turn_off_as_the_state_does() {
    let mem = Mem::default();
    let app = working(&mem);
    let other = HookEvent { name: "Stop".to_owned(), reply: Some("x".to_owned()), ..HookEvent::default() };
    app.hook_event(Some(&task(&mem).id), None, &other).unwrap();
    assert_eq!((states(&mem), rows(&mem)[0].reply.clone()), (vec![TurnState::Interrupted], String::new()));
}

#[test]
fn esc_stop_done_and_archive_cut_the_turn_off() {
    for how in ["esc", "stop", "done", "archive"] {
        let mem = Mem::default();
        let app = working(&mem);
        set_turn(&mem, 0, Turn::Working);
        match how {
            "esc" => drop(app.esc_task("000001", false).unwrap()),
            "stop" => drop(app.stop_report("000001").unwrap()),
            "done" => drop(app.complete_task("000001", Force::Yes).unwrap()),
            _ => drop(app.archive_task("000001", Force::Yes).unwrap()),
        }
        let got = rows(&mem);
        assert_eq!(
            (got[0].state, got[0].reply.as_str(), got[0].ended_at.is_some()),
            (TurnState::Interrupted, "", true),
            "{how}"
        );
    }
}

#[test]
fn a_lost_session_found_at_boot_or_by_sync_cuts_the_turn_off() {
    for how in ["boot", "sync"] {
        let mem = Mem::default();
        let app = working(&mem);
        set_turn(&mem, 0, Turn::Working);
        let (lost, _) = with_sessions(&mem, &[]);
        if how == "boot" {
            lost.reconcile_boot();
        } else {
            lost.sync(false).unwrap();
        }
        assert_eq!(states(&mem), [TurnState::Interrupted], "{how}");
        drop(app);
    }
}

#[test]
fn a_clean_exit_and_a_crash_exit_cut_the_turn_off() {
    for status in [ExitStatus::Success, ExitStatus::Failure] {
        let mem = Mem::default();
        let app = working(&mem);
        let t = task(&mem);
        app.runtime_exited(&t.id, t.runtime_id.as_ref().unwrap(), status).unwrap();
        assert_eq!(states(&mem), [TurnState::Interrupted], "{status:?}");
    }
}

#[test]
fn a_failed_turn_write_never_fails_the_hook_or_the_state_change() {
    let mem = Mem { fail_turns: true, ..Mem::default() };
    seed(&mem, Runtime::Live, Turn::Waiting);
    let (app, _) = with_sessions(&mem, &[NAME]);
    hook(&app, &mem, "UserPromptSubmit", Some("p"), None).unwrap();
    assert_eq!(task(&mem).turn, Turn::Working);
    hook(&app, &mem, "Stop", None, Some("r")).unwrap();
    assert_eq!(task(&mem).turn, Turn::Waiting);
}

#[test]
fn both_texts_are_stored_as_received_then_cut_on_a_character_boundary() {
    let mem = Mem::default();
    seed(&mem, Runtime::Live, Turn::Waiting);
    let (app, _) = with_sessions(&mem, &[NAME]);
    let secret = "use password=hunter2hunter2 now";
    hook(&app, &mem, "UserPromptSubmit", Some(secret), None).unwrap();
    let long = "é".repeat(TURN_TEXT_MAX);
    hook(&app, &mem, "Stop", None, Some(&long)).unwrap();
    let got = rows(&mem);
    assert!(got[0].prompt == secret, "{}", got[0].prompt.len());
    assert!(got[0].reply.len() <= TURN_TEXT_MAX && got[0].reply.len() > TURN_TEXT_MAX - 2);
    assert!(got[0].reply.chars().all(|c| c == 'é'));
}

#[test]
fn any_turn_row_keeps_a_task_out_of_a_purge() {
    let mem = Mem::default();
    seed(&mem, Runtime::None, Turn::New);
    mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done;
    let (app, _) = with_sessions(&mem, &[]);
    assert_eq!(app.purge_candidates().unwrap().len(), 1, "no turn row");
    mem.turns.open(&task(&mem).id, "p", NOW).unwrap();
    assert_eq!(app.purge_candidates().unwrap().len(), 0, "an open turn counts");
}
