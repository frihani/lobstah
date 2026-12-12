//! The product safety rules over the real `Dispatch` with the strict fake.

use lobstah_core::channel::Name;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::AppError;

use super::fake::*;
use super::*;

#[test]
fn restart_is_the_attach_use_case_only() {
    let run = |result: Result<bool, AppError>, lifecycle: Lifecycle| {
        let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the answer is set on the fake
        fake.changed = result;
        fake.task.lifecycle = lifecycle;
        fake.run(Name::Restart, "").split_off(3)
    };
    assert_eq!(run(Ok(false), Lifecycle::Open), seq(&["restart_task:t1", &format!("reply:{RUNNING}")]));
    assert_eq!(
        run(Err(AppError::TaskDone), Lifecycle::Archived),
        seq(&["restart_task:t1", "get:t1", &format!("reply:{ARCHIVED_LINE}")])
    );
    assert_eq!(
        run(Err(AppError::TaskDone), Lifecycle::Done),
        seq(&["restart_task:t1", "get:t1", &format!("reply:{DONE_LINE}")])
    );
    assert_eq!(run(Err(AppError::RecoveryRequired), Lifecycle::Open), seq(&["restart_task:t1", "offer_recover:t1"]));
    assert_eq!(
        run(Err(AppError::Storage), Lifecycle::Open),
        seq(&["restart_task:t1", &format!("reply:{FAILED_LINE}")])
    );
}

#[test]
fn a_use_case_error_gives_the_fixed_line_and_nothing_else() {
    for (name, last) in [(Name::Reopen, "reopen_task:t1"), (Name::Stop, "stop:t1")] {
        let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the failure is set on the fake
        fake.changed = Err(AppError::Storage);
        assert_eq!(fake.run(name, "").split_off(3), seq(&[last, &format!("reply:{FAILED}")]));
    }
    let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the failure is set on the fake
    fake.rename = Err(AppError::InvalidInput("x"));
    assert_eq!(fake.run(Name::Rename, "t").last().unwrap(), &format!("reply:{RENAME_REFUSED}"));
    let mut fake = Fake::new(true, &[]); // no-mut: the failure is set on the fake
    fake.open = Err(AppError::Storage);
    assert_eq!(fake.run(Name::Tasks, ""), seq(&["top_level", "list_open", &format!("reply:{FAILED}")]));
    let mut fake = Fake::new(true, &[]); // no-mut: the list is set on the fake
    fake.open = Ok(Vec::new());
    assert_eq!(fake.run(Name::Tasks, ""), seq(&["top_level", "list_open", &format!("reply:{NO_OPEN_TASKS}")]));
}

#[test]
fn a_failed_lookup_logs_one_fixed_line_and_runs_nothing() {
    let got = Fake::new(false, &[Look::Fail]).run(Name::Done, "");
    assert_eq!(got, seq(&["top_level", "task_at", "log:fake: the lookup failed"]));
    let got = Fake::new(false, &[Look::Task, Look::Fail]).run(Name::Done, "");
    assert_eq!(got, seq(&["top_level", "task_at", "task_at", "log:fake: the lookup failed"]));
    let got = Fake::new(false, &[Look::Task, Look::Nobody]).run(Name::Done, "");
    assert_eq!(got, seq(&["top_level", "task_at", "task_at", "reply:NO_TASK"]));
}

#[test]
fn the_list_and_the_status_shape_and_redact_titles_and_the_log_holds_no_argument() {
    let mut fake = Fake::new(true, &[]); // no-mut: the titles are set on the fake
    fake.open = Ok(vec![record(2, &format!("{} {SECRET}", "f".repeat(29)))]);
    let got = fake.run(Name::Tasks, "").join("\n");
    assert!(!got.contains("ghp") && got.contains("redacted"), "{got}");
    let got = Fake::new(false, &[Look::Task, Look::Task]).run(Name::Rename, SECRET);
    assert!(got.iter().all(|c| !c.starts_with("log:")), "{got:?}");
    assert!(got.iter().filter(|c| c.starts_with("reply:")).all(|c| !c.contains("ghp")), "{got:?}");
}

#[test]
fn a_list_longer_than_the_cap_ends_with_the_count_of_the_rest() {
    let mut fake = Fake::new(true, &[]); // no-mut: the list is set on the fake
    fake.open = Ok((0..23_u8).map(|n| record(n + 1, "t")).collect());
    let got = fake.run(Name::Tasks, "");
    assert_eq!(got.iter().filter(|c| *c == "queued").count(), 20);
    assert!(got.last().unwrap().ends_with("\nand 3 more"), "{got:?}");
}

#[test]
fn a_failed_get_answers_the_fixed_line_and_nothing_else() {
    let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the failure is set on the fake
    fake.get_fails = Some(AppError::Storage);
    assert_eq!(
        fake.run(Name::Status, ""),
        seq(&["top_level", "task_at", "task_at", "get:t1", &format!("reply:{FAILED}")])
    );
}

#[test]
fn restart_of_a_finished_task_whose_get_fails_answers_the_restart_failed_line() {
    let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the failures are set on the fake
    fake.changed = Err(AppError::TaskDone);
    fake.get_fails = Some(AppError::Storage);
    assert_eq!(
        fake.run(Name::Restart, ""),
        seq(&["top_level", "task_at", "task_at", "restart_task:t1", "get:t1", &format!("reply:{FAILED_LINE}")])
    );
}
