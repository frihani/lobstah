//! A prompt given at create is typed into the session once, however often the session starts.

use super::input::pasted;
use super::*;
use crate::FirstPrompt;

fn start(app: &Tasks, mem: &Mem, source: &str) {
    let r = row(mem, 0);
    let got = HookEvent {
        name: "SessionStart".to_owned(),
        session_id: Some(r.claude_session_id),
        source: Some(source.to_owned()),
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &got).unwrap();
    for scheduled in app.take_scheduled() {
        app.deliver_scheduled(&scheduled);
    }
}

#[test]
fn a_create_prompt_is_typed_once_and_a_resume_start_types_nothing_more() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    let got = app.create_with_prompt(&input("/w/p"), "first", "telegram").unwrap();
    assert_eq!(got.1, FirstPrompt::Queued);
    start(&app, &mem, "startup");
    assert_eq!(pasted(&tmux, &mem), ["first"]);
    start(&app, &mem, "resume");
    assert_eq!(pasted(&tmux, &mem), ["first"]);
}
