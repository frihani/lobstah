use super::*;

fn live(mem: &Mem, app: &Tasks) {
    let r = row(mem, 0);
    let start =
        HookEvent { name: "SessionStart".to_owned(), session_id: Some(r.claude_session_id), ..HookEvent::default() };
    app.hook_event(Some(&r.id), None, &start).unwrap();
}

fn stop(app: &Tasks, mem: &Mem, index: usize, session_of: usize, reply: Option<&str>) -> Result<(), AppError> {
    let r = row(mem, index);
    let event = HookEvent {
        name: "Stop".to_owned(),
        session_id: Some(row(mem, session_of).claude_session_id),
        prompt: None,
        reply: reply.map(str::to_owned),
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &event)
}

fn offer(app: &Tasks, mem: &Mem, limit: Option<usize>) -> Vec<String> {
    app.task_commands(row(mem, 0).id.as_str(), limit).unwrap().1
}

#[test]
fn a_stop_from_the_own_session_stores_the_reply_and_it_is_offered() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    live(&mem, &app);
    let r = row(&mem, 0);
    let ask = HookEvent {
        name: "UserPromptSubmit".to_owned(),
        session_id: Some(r.claude_session_id),
        prompt: Some("Fix it.".to_owned()),
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &ask).unwrap();
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    stop(&app, &mem, 0, 0, Some("do this\n! make test")).unwrap();
    assert_eq!(offer(&app, &mem, None), vec!["make test".to_owned()]);
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
}

#[test]
fn another_session_an_empty_reply_and_other_events_store_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    live(&mem, &app);
    stop(&app, &mem, 0, 1, Some("! other")).unwrap();
    stop(&app, &mem, 0, 0, Some("  \n")).unwrap();
    stop(&app, &mem, 0, 0, None).unwrap();
    assert!(mem.replies.lock().unwrap().is_empty());
    let r = row(&mem, 0);
    let start = HookEvent {
        name: "SessionStart".to_owned(),
        session_id: Some(r.claude_session_id),
        prompt: None,
        reply: Some("! x".to_owned()),
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &start).unwrap();
    assert!(mem.replies.lock().unwrap().is_empty());
}

#[test]
fn replies_list_newest_first_with_repeats_dropped_and_a_limit() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    live(&mem, &app);
    for text in ["! a\n! b", "! c", "! a", "! d\n! e"] {
        stop(&app, &mem, 0, 0, Some(text)).unwrap();
    }
    assert_eq!(offer(&app, &mem, None), ["d", "e", "a"]);
    assert_eq!(offer(&app, &mem, Some(5)), ["d", "e", "a", "c", "b"]);
    assert_eq!(offer(&app, &mem, Some(1)), ["d"]);
    for bad in [0, 11] {
        let got = app.task_commands(row(&mem, 0).id.as_str(), Some(bad));
        assert!(matches!(got, Err(AppError::InvalidInput(_))), "{bad}");
        let missing = app.task_commands("no-such-task", Some(bad));
        assert!(matches!(missing, Err(AppError::InvalidInput(_))), "limit first: {bad}");
    }
}

#[test]
fn only_the_newest_ten_replies_are_kept_per_task() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    live(&mem, &app);
    for n in 0..11 {
        stop(&app, &mem, 0, 0, Some(&format!("! cmd{n}"))).unwrap();
    }
    let all = offer(&app, &mem, Some(10));
    assert_eq!(all.len(), 10);
    assert_eq!((all.first().map(String::as_str), all.last().map(String::as_str)), (Some("cmd10"), Some("cmd1")));
}

#[test]
fn a_failed_reply_write_does_not_stop_the_turn_change() {
    let (mem, tmux) = (Mem { fail_add_reply: true, ..Mem::default() }, FakeTmux::default());
    let app = two(&mem, &tmux);
    live(&mem, &app);
    let r = row(&mem, 0);
    let ask = HookEvent {
        name: "UserPromptSubmit".to_owned(),
        session_id: Some(r.claude_session_id),
        prompt: Some("Fix it.".to_owned()),
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &ask).unwrap();
    stop(&app, &mem, 0, 0, Some("! make")).unwrap();
    assert_eq!(row(&mem, 0).turn, Turn::Waiting);
    assert!(offer(&app, &mem, None).is_empty());
}

#[test]
fn the_debug_text_of_an_event_holds_no_reply_or_prompt() {
    let event = HookEvent {
        name: "Stop".to_owned(),
        session_id: None,
        prompt: Some("SECRET-PROMPT".to_owned()),
        reply: Some("SECRET-REPLY".to_owned()),
        ..HookEvent::default()
    };
    let shown = format!("{event:?}");
    assert!(!shown.contains("SECRET") && shown.contains("reply_bytes: Some(12)"), "{shown}");
}

#[path = "mirror.rs"]
mod mirror;
