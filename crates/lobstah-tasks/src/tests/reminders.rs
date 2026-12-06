use super::*;
use lobstah_core::reminder::{WRAPPER, strip};

const DUE: &str = "2030-05-06T07:08:00Z";

fn app_with_task() -> (Mem, Tasks, TaskId) {
    let mem = Mem::default();
    let app = make(&mem, &FakeTmux::default());
    let id = app.create_task(&input("/w/p")).unwrap().task_id;
    (mem, app, id)
}

fn new<'a>(selector: &'a str, prompt: &'a str, due_at: &'a str, recur: &'a str) -> NewReminder<'a> {
    NewReminder { selector, prompt, due_at, recur, keep_open: false }
}

fn row(id: &str, task: &TaskId, due: &str) -> ReminderRow {
    ReminderRow {
        id: id.to_owned(),
        task_id: task.clone(),
        prompt: reminder::wrap("p"),
        created_at: "2030-01-01T00:00:00Z".to_owned(),
        due_at: due.to_owned(),
        fired_at: String::new(),
        fired_via: String::new(),
        cancelled_at: String::new(),
        recur: String::new(),
        keep_open: false,
        stuck_notified_at: String::new(),
    }
}

use lobstah_core::reminder;

#[test]
fn create_stores_the_wrapped_trimmed_prompt() {
    let (mem, app, id) = app_with_task();
    let made = app.create_reminder(&new(id.as_str(), "  check the build \n", DUE, "")).unwrap();
    assert_eq!(made.row.prompt, format!("{WRAPPER}\n\ncheck the build"));
    assert_eq!(strip(&made.row.prompt), "check the build");
    assert_eq!((made.row.due_at.as_str(), made.row.created_at.as_str()), (DUE, "2030-01-02T03:04:05Z"));
    assert_eq!(made.task_short_id, id.short_id().to_string());
    assert_eq!(mem.list_reminders(true).unwrap().len(), 1);
}

#[test]
fn create_keeps_the_rule_the_flag_and_a_past_time() {
    let (_, app, id) = app_with_task();
    let made = app
        .create_reminder(&NewReminder {
            keep_open: true,
            ..new(id.as_str(), "x", "2001-01-01T00:00:00Z", "weekly:Tue:09:00")
        })
        .unwrap();
    assert_eq!((made.row.recur.as_str(), made.row.keep_open), ("weekly:Tue:09:00", true));
    assert_eq!(made.row.due_at, "2001-01-01T00:00:00Z");
}

#[test]
fn create_checks_in_the_spec_order_and_writes_nothing_on_failure() {
    let (mem, app, id) = app_with_task();
    let bad = |n: NewReminder<'_>| app.create_reminder(&n).unwrap_err();
    assert_eq!(bad(new("", " \n", "", "nope")), ReminderError::Invalid("the prompt is empty".into()));
    assert_eq!(bad(new("", "x", "", "nope")), ReminderError::Invalid("due_at is required".into()));
    assert_eq!(bad(new("", "x", "0001-01-01T00:00:00Z", "nope")), ReminderError::Invalid("due_at is required".into()));
    assert_eq!(bad(new("", "x", "later", "nope")), ReminderError::Invalid("due_at is not a time".into()));
    assert_eq!(bad(new(" ", "x", DUE, "nope")), ReminderError::Invalid("the task selector is empty".into()));
    let rule = bad(new("missing", "x", DUE, "yearly:1"));
    assert_eq!(
        rule.to_string(),
        "recur \"yearly:1\": unknown kind \"yearly\" (want daily, weekly, monthly, or hourly)"
    );
    assert_eq!(bad(new("missing", "x", DUE, "")), ReminderError::Task(AppError::NotFound));
    assert!(matches!(bad(new(id.as_str(), "x", DUE, "daily:25:00")), ReminderError::Invalid(_)));
    assert!(mem.list_reminders(true).unwrap().is_empty());
}

#[test]
fn create_accepts_a_done_task() {
    let (_, app, id) = app_with_task();
    app.complete_task(id.as_str(), Force::Yes).unwrap();
    assert!(app.create_reminder(&new(id.as_str(), "x", DUE, "")).is_ok());
}

#[test]
fn list_orders_pending_first_then_fired_and_hides_cancelled() {
    let (mem, app, id) = app_with_task();
    let mut fired = row("f0000000-0000-4000-8000-000000000001", &id, "2030-01-01T00:00:00Z"); // no-mut: fields are edited below
    fired.fired_at = "2030-01-01T00:00:01Z".into();
    fired.fired_via = "inject".into();
    let mut gone = row("c0000000-0000-4000-8000-000000000001", &id, "2030-01-01T00:00:00Z"); // no-mut: fields are edited below
    gone.cancelled_at = "2030-01-01T00:00:01Z".into();
    for r in [
        row("b0000000-0000-4000-8000-000000000001", &id, "2030-03-01T00:00:00Z"),
        fired,
        gone,
        row("a0000000-0000-4000-8000-000000000001", &id, "2030-02-01T00:00:00Z"),
    ] {
        mem.insert_reminder(&r).unwrap();
    }
    let ids = |all| {
        let list = app.list_reminders(all).unwrap();
        list.iter().map(|i| i.row.id[..1].to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(ids(false), ["a", "b"]);
    assert_eq!(ids(true), ["a", "b", "f"]);
}

#[test]
fn cancel_by_short_or_full_id_keeps_the_row() {
    let (mem, app, id) = app_with_task();
    let one = app.create_reminder(&new(id.as_str(), "x", DUE, "")).unwrap();
    let two = app.create_reminder(&new(id.as_str(), "y", DUE, "")).unwrap();
    app.cancel_reminder(&reminder::short_id(&one.row.id)).unwrap();
    app.cancel_reminder(&two.row.id).unwrap();
    assert!(app.list_reminders(true).unwrap().is_empty());
    let kept = mem.find_reminders(&one.row.id).unwrap();
    assert_eq!(kept[0].cancelled_at, "2030-01-02T03:04:05Z");
}

#[test]
fn cancel_refuses_unknown_blank_fired_cancelled_and_ambiguous() {
    let (mem, app, id) = app_with_task();
    assert_eq!(app.cancel_reminder("  "), Err(ReminderError::Invalid("the reminder id is empty".into())));
    assert_eq!(app.cancel_reminder("zzzzzz"), Err(ReminderError::NotFound("reminder not found: zzzzzz".into())));
    let mut fired = row("f0000000-0000-4000-8000-000000000001", &id, DUE); // no-mut: fields are edited below
    fired.fired_at = "2030-01-01T00:00:01Z".into();
    fired.fired_via = "queue".into();
    mem.insert_reminder(&fired).unwrap();
    assert_eq!(
        app.cancel_reminder("f00000"),
        Err(ReminderError::Resolved("reminder already fired: f0000000-0000-4000-8000-000000000001".into()))
    );
    let one = app.create_reminder(&new(id.as_str(), "x", DUE, "")).unwrap();
    app.cancel_reminder(&one.row.id).unwrap();
    let again = app.cancel_reminder(&reminder::short_id(&one.row.id)).unwrap_err();
    assert_eq!(again, ReminderError::Resolved(format!("reminder already cancelled: {}", one.row.id)));
    mem.insert_reminder(&row("d0000000-0000-4000-8000-000000000001", &id, DUE)).unwrap();
    mem.insert_reminder(&row("d0000000-0000-4000-8000-000000000002", &id, DUE)).unwrap();
    let many = app.cancel_reminder("d00000").unwrap_err();
    let ReminderError::Invalid(text) = many else { panic!("{many:?}") };
    assert!(
        text.contains("matches 2 reminders") && text.contains("000000000001") && text.contains("000000000002"),
        "{text}"
    );
}

#[test]
fn a_deleted_task_loses_its_reminders() {
    let (mem, app, id) = app_with_task();
    app.create_reminder(&new(id.as_str(), "x", DUE, "")).unwrap();
    mem.delete(&id).unwrap();
    assert!(mem.list_reminders(true).unwrap().is_empty());
}

#[test]
fn debug_never_shows_the_prompt() {
    let (_, app, id) = app_with_task();
    let made = app.create_reminder(&new(id.as_str(), "secret words", DUE, "")).unwrap();
    assert!(!format!("{made:?}").contains("secret"));
}

#[test]
fn a_prompt_over_the_bound_is_cut_but_keeps_the_wrapper() {
    let (mem, app, id) = app_with_task();
    let long = "x".repeat(crate::TURN_TEXT_MAX + 100);
    let made = app.create_reminder(&new(id.as_str(), &long, DUE, "")).unwrap();
    assert_eq!(made.row.prompt.len(), crate::TURN_TEXT_MAX);
    assert!(made.row.prompt.starts_with(WRAPPER));
    assert_eq!(mem.list_reminders(true).unwrap()[0].prompt, made.row.prompt);
    let seen = strip(&made.row.prompt);
    assert_eq!(seen.len(), crate::TURN_TEXT_MAX - WRAPPER.len() - 2);
    assert!(seen.chars().all(|c| c == 'x'));
}
