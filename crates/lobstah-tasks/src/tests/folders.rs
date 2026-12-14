use super::*;
use crate::folder::Exists;

const ROOT: &str = "/r";

fn planned(mem: &Mem, tmux: &FakeTmux, exists: Exists) -> Tasks {
    two(mem, tmux).with_folders(FolderPlan::new(ROOT.to_owned(), "{slug}".to_owned(), exists))
}

fn free() -> Exists {
    Box::new(|_| Ok(false))
}

fn prompt(app: &Tasks, mem: &Mem, index: usize, text: &str) -> Result<(), AppError> {
    let r = row(mem, index);
    let event = HookEvent {
        name: "UserPromptSubmit".to_owned(),
        session_id: Some(r.claude_session_id.clone()),
        prompt: Some(text.to_owned()),
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), r.runtime_id.as_ref(), &event)
}

fn path_of(mem: &Mem, index: usize) -> Option<String> {
    let id = row(mem, index).id;
    mem.paths.lock().unwrap().iter().find(|(t, _)| *t == id).map(|(_, p)| p.clone())
}

fn assert_named_and_working(mem: &Mem) {
    assert_eq!(row(mem, 0).title, "Fix the login bug.");
    assert_eq!(row(mem, 0).turn, Turn::Working);
}

fn started(mem: &Mem, app: &Tasks) {
    let r = row(mem, 0);
    let event = HookEvent {
        name: "SessionStart".to_owned(),
        session_id: Some(r.claude_session_id),
        prompt: None,
        reply: None,
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &event).unwrap();
}

#[test]
fn a_path_is_planned_at_the_first_prompt() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = planned(&mem, &tmux, free());
    started(&mem, &app);
    prompt(&app, &mem, 0, "Fix the login bug. Then more.").unwrap();
    assert_eq!(path_of(&mem, 0).as_deref(), Some("/r/fix-the-login-bug"));
    assert_named_and_working(&mem);
}

#[test]
fn a_failing_path_read_does_not_stop_the_turn_change() {
    let (mem, tmux) = (Mem { fail_task_paths: true, ..Mem::default() }, FakeTmux::default());
    let app = planned(&mem, &tmux, free());
    started(&mem, &app);
    assert_eq!(prompt(&app, &mem, 0, "Fix the login bug. Then more."), Ok(()));
    assert_named_and_working(&mem);
    assert_eq!(path_of(&mem, 0), None);
}

#[test]
fn a_failing_path_write_does_not_stop_the_turn_change() {
    let (mem, tmux) = (Mem { fail_set_task_path: true, ..Mem::default() }, FakeTmux::default());
    let app = planned(&mem, &tmux, free());
    started(&mem, &app);
    assert_eq!(prompt(&app, &mem, 0, "Fix the login bug. Then more."), Ok(()));
    assert_named_and_working(&mem);
    assert_eq!(path_of(&mem, 0), None);
}

#[test]
fn a_disk_check_that_fails_plans_no_path_and_the_hook_succeeds() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = planned(&mem, &tmux, Box::new(|_| Err(AppError::Runtime)));
    started(&mem, &app);
    assert_eq!(prompt(&app, &mem, 0, "Fix the login bug. Then more."), Ok(()));
    assert_named_and_working(&mem);
    assert_eq!(path_of(&mem, 0), None);
}

#[test]
fn a_path_another_task_holds_gets_the_short_id() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    mem.paths.lock().unwrap().push((unknown_task(), "/r/fix-the-login-bug".to_owned()));
    let app = planned(&mem, &tmux, free());
    started(&mem, &app);
    prompt(&app, &mem, 0, "Fix the login bug. Then more.").unwrap();
    let want = format!("/r/fix-the-login-bug-{}", row(&mem, 0).short_id);
    assert_eq!(path_of(&mem, 0).as_deref(), Some(want.as_str()));
}

#[test]
fn a_path_on_disk_gets_the_short_id() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = planned(&mem, &tmux, Box::new(|p| Ok(p == "/r/fix-the-login-bug")));
    started(&mem, &app);
    prompt(&app, &mem, 0, "Fix the login bug. Then more.").unwrap();
    let want = format!("/r/fix-the-login-bug-{}", row(&mem, 0).short_id);
    assert_eq!(path_of(&mem, 0).as_deref(), Some(want.as_str()));
}

#[test]
fn a_name_over_255_bytes_plans_no_path() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let template = format!("{}{{slug}}", "a".repeat(250));
    let app = two(&mem, &tmux).with_folders(FolderPlan::new(ROOT.to_owned(), template, free()));
    started(&mem, &app);
    prompt(&app, &mem, 0, "Fix the login bug. Then more.").unwrap();
    assert_named_and_working(&mem);
    assert_eq!(path_of(&mem, 0), None);
}
