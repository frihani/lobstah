use super::*;
use crate::RunSource::{Offer, Typed};

fn event(name: &str, session: usize, mem: &Mem, reply: Option<&str>) -> HookEvent {
    HookEvent {
        name: name.to_owned(),
        session_id: Some(row(mem, session).claude_session_id),
        prompt: (name == "UserPromptSubmit").then(|| "go".to_owned()),
        reply: reply.map(str::to_owned),
        ..HookEvent::default()
    }
}

fn send_event(app: &Tasks, mem: &Mem, name: &str, reply: Option<&str>) {
    app.hook_event(Some(&row(mem, 0).id), None, &event(name, 0, mem, reply)).unwrap();
}

/// A live task with the reply `! make test` stored and a waiting turn.
fn ready() -> (Mem, FakeTmux, Tasks) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    send_event(&app, &mem, "SessionStart", None);
    send_event(&app, &mem, "Stop", Some("run\n! make test"));
    (mem, tmux, app)
}

fn sent(tmux: &FakeTmux) -> Vec<String> {
    tmux.calls.lock().unwrap().iter().filter(|c| c.starts_with("send:")).cloned().collect()
}

fn id(mem: &Mem) -> String {
    row(mem, 0).id.as_str().to_owned()
}

#[test]
fn an_offered_command_goes_to_the_exact_session_with_the_prefix() {
    let (mem, tmux, app) = ready();
    let before = row(&mem, 0);
    app.run_command(&id(&mem), "make test", Offer).unwrap();
    assert_eq!(sent(&tmux), [format!("send:{}:! make test", row(&mem, 0).tmux_session)]);
    assert_eq!(row(&mem, 0), before);
}

#[test]
fn a_command_that_is_not_offered_is_refused_without_its_text_in_the_error() {
    let (mem, tmux, app) = ready();
    let got = app.run_command(&id(&mem), "make secret-test", Offer).unwrap_err();
    assert_eq!(got, AppError::InvalidInput("the command is no longer offered"));
    assert!(!got.to_string().contains("secret"));
    assert!(app.run_command(&id(&mem), "make tes", Offer).is_err());
    assert!(app.run_command(&id(&mem), "make test ", Offer).is_err());
    assert!(sent(&tmux).is_empty());
}

#[test]
fn a_working_turn_and_a_dialog_refuse_and_send_nothing() {
    let (mem, tmux, app) = ready();
    send_event(&app, &mem, "UserPromptSubmit", None);
    assert_eq!(row(&mem, 0).turn, Turn::Working);
    assert!(matches!(app.run_command(&id(&mem), "make test", Offer), Err(AppError::InvalidInput(_))));
    assert!(matches!(app.run_command(&id(&mem), "echo hi", Typed), Err(AppError::InvalidInput(_))));
    assert!(sent(&tmux).is_empty());
}

#[test]
fn a_task_without_a_live_runtime_refuses() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    assert_eq!(row(&mem, 0).runtime, Runtime::Starting);
    assert!(matches!(app.run_command(&id(&mem), "echo hi", Typed), Err(AppError::InvalidInput(_))));
    assert!(sent(&tmux).is_empty());
}

#[test]
fn a_done_task_refuses() {
    let (mem, tmux, app) = ready();
    app.complete_task(&id(&mem), Force::Yes).unwrap();
    assert_eq!(app.run_command(&id(&mem), "make test", Offer), Err(AppError::TaskDone));
    assert!(sent(&tmux).is_empty());
}

#[test]
fn a_typed_command_needs_clean_text_and_balanced_quotes() {
    let (mem, tmux, app) = ready();
    app.run_command(&id(&mem), "echo \"a b\" | wc -l", Typed).unwrap();
    for bad in ["", "a\tb", "a\nb", "a\u{1}b", "echo 'x", "ab\\"] {
        assert!(app.run_command(&id(&mem), bad, Typed).is_err(), "{bad:?}");
    }
    assert!(app.run_command(&id(&mem), &"a".repeat(1001), Typed).is_err());
    assert_eq!(sent(&tmux).len(), 1);
}

#[test]
fn an_unknown_selector_sends_nothing() {
    let (_mem, tmux, app) = ready();
    assert!(app.run_command("no-such-task", "make test", Offer).is_err());
    assert!(sent(&tmux).is_empty());
}
