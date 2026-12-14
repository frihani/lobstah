//! The session title cache: set at `SessionStart`, applied only at Done or Archived.

use super::input::event;
use super::*;

fn start(app: &Tasks, mem: &Mem, source: &str, title: &str) -> Result<(), AppError> {
    let r = row(mem, 0);
    let got = HookEvent {
        name: "SessionStart".to_owned(),
        session_id: Some(r.claude_session_id),
        source: Some(source.to_owned()),
        session_title: Some(title.to_owned()),
        ..HookEvent::default()
    };
    app.hook_event(Some(&r.id), None, &got)
}

fn cached(mem: &Mem) -> Option<String> {
    mem.pending_title(&row(mem, 0).id).unwrap()
}

fn fixture() -> (Mem, Tasks) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = two(&mem, &tmux);
    (mem, app)
}

#[test]
fn a_resume_start_with_a_new_title_stores_it() {
    let (mem, app) = fixture();
    start(&app, &mem, "resume", "X").unwrap();
    assert_eq!(cached(&mem).as_deref(), Some("X"));
    assert_eq!(row(&mem, 0).title, "a");
}

#[test]
fn compact_and_fork_store_it_and_the_newest_title_wins() {
    let (mem, app) = fixture();
    start(&app, &mem, "compact", "first").unwrap();
    assert_eq!(cached(&mem).as_deref(), Some("first"));
    start(&app, &mem, "fork", "second").unwrap();
    assert_eq!(cached(&mem).as_deref(), Some("second"));
}

#[test]
fn startup_and_other_sources_store_nothing() {
    let (mem, app) = fixture();
    for source in ["startup", "clear", ""] {
        start(&app, &mem, source, "X").unwrap();
    }
    assert_eq!(cached(&mem), None);
}

#[test]
fn a_title_equal_to_the_task_title_stores_nothing() {
    let (mem, app) = fixture();
    start(&app, &mem, "resume", "a").unwrap();
    assert_eq!(cached(&mem), None);
}

#[test]
fn an_empty_title_stores_nothing() {
    let (mem, app) = fixture();
    start(&app, &mem, "resume", "").unwrap();
    app.hook_event(Some(&row(&mem, 0).id), None, &event("SessionStart", &mem, None, None)).unwrap();
    assert_eq!(cached(&mem), None);
}

#[test]
fn done_applies_the_cached_title_to_an_untouched_default_and_clears_it() {
    let (mem, app) = fixture();
    start(&app, &mem, "resume", "Better name").unwrap();
    assert_eq!(row(&mem, 0).title, "a", "never applied at SessionStart");
    let moved = app.complete_task("000001", Force::No).unwrap();
    assert_eq!((row(&mem, 0).title.as_str(), moved.task.title.as_str()), ("Better name", "Better name"));
    assert_eq!(cached(&mem), None);
    app.reopen_task("000001").unwrap();
    app.rename_task("000001", "Mine").unwrap();
    app.complete_task("000001", Force::No).unwrap();
    assert_eq!(row(&mem, 0).title, "Mine", "a second finish never reapplies it");
}

#[test]
fn archive_applies_it_too_and_a_first_prompt_title_counts_as_the_default() {
    let (mem, app) = fixture();
    let first = event("UserPromptSubmit", &mem, Some("Fix the login bug. Then more."), None);
    app.hook_event(Some(&row(&mem, 0).id), None, &first).unwrap();
    assert_eq!(row(&mem, 0).title, "Fix the login bug.");
    start(&app, &mem, "compact", "Login fix").unwrap();
    app.archive_task("000001", Force::No).unwrap();
    assert_eq!((row(&mem, 0).title.as_str(), cached(&mem)), ("Login fix", None));
}

#[test]
fn a_renamed_task_keeps_its_title_and_the_cache_is_cleared() {
    let (mem, app) = fixture();
    start(&app, &mem, "resume", "Better name").unwrap();
    app.rename_task("000001", "Owner choice").unwrap();
    assert_eq!(cached(&mem).as_deref(), Some("Better name"), "rename does not touch the cache");
    app.complete_task("000001", Force::No).unwrap();
    assert_eq!((row(&mem, 0).title.as_str(), cached(&mem)), ("Owner choice", None));
}

#[test]
fn a_store_failure_does_not_fail_the_hook() {
    let (mem, tmux) = (Mem { fail_set_pending: true, ..Mem::default() }, FakeTmux::default());
    let app = two(&mem, &tmux);
    assert_eq!(start(&app, &mem, "resume", "X"), Ok(()));
    assert_eq!(cached(&mem), None);
}

/// Records each topic update as its title.
#[derive(Default)]
struct Topics(std::sync::Mutex<Vec<String>>);

impl crate::Notifier for Topics {
    fn surface_changed(&self, _: &TaskId, title: &str, _: lobstah_core::channel::Phase) {
        self.0.lock().unwrap().push(title.to_owned());
    }
}

fn with_topics() -> (Mem, Tasks, std::sync::Arc<Topics>) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let topics = std::sync::Arc::new(Topics::default());
    let app = two(&mem, &tmux).with_notifier(std::sync::Arc::clone(&topics) as std::sync::Arc<dyn crate::Notifier>);
    (mem, app, topics)
}

#[test]
fn one_finish_with_an_applied_title_queues_one_topic_update_with_the_new_title() {
    let (mem, app, topics) = with_topics();
    start(&app, &mem, "resume", "Better name").unwrap();
    app.complete_task("000001", Force::No).unwrap();
    assert_eq!(*topics.0.lock().unwrap(), ["Better name"]);
}

#[test]
fn a_plain_rename_still_notifies_the_topic() {
    let (mem, app, topics) = with_topics();
    app.rename_task("000001", "Mine").unwrap();
    assert_eq!(*topics.0.lock().unwrap(), ["Mine"]);
    assert_eq!(row(&mem, 0).title, "Mine");
}
