//! The commands over the real `Dispatch` with the strict fake: the table of every command in every place kind.

use lobstah_core::channel::{Command, Name, parse_command, passes_to_claude};

use super::fake::*;
use super::*;

#[test]
fn every_command_in_every_place_kind_calls_its_use_case_and_answers() {
    let task = |tail: &[&str], reply: String| {
        let mut calls = with(&["top_level", "task_at", "task_at"], &seq(tail)); // no-mut: the reply is appended
        calls.push(reply);
        calls
    };
    let refuse = |w: &str| seq(&["top_level", "task_at", &format!("reply:{w}")]);
    let own = |w: &str| seq(&["top_level", "task_at", "task_at", &format!("reply:{w}")]);
    let rows: Vec<(Name, &str, Vec<String>)> = vec![
        (Name::Tasks, "", refuse("TOP_ONLY")),
        (Name::New, "x", refuse("TOP_ONLY")),
        (Name::New, "", refuse("TOP_ONLY")),
        (Name::Help, "", refuse("TOP_ONLY")),
        (Name::Recover, "", seq(&["top_level", "task_at", "task_at", "offer_recover:t1"])),
        (Name::Status, "", task(&["get:t1", "queued"], status_reply())),
        (Name::Done, "", task(&["complete:t1", &format!("reply:{DONE}")], format!("reply:{DONE_HINT}"))),
        (Name::Archive, "", task(&["archive:t1"], format!("reply:{ARCHIVED_NOW}"))),
        (Name::Reopen, "", task(&["reopen_task:t1"], format!("reply:{REOPENED}"))),
        (Name::Stop, "", task(&["stop:t1"], format!("reply:{STOPPED}"))),
        (Name::Esc, "", task(&["esc:t1"], format!("reply:{INTERRUPTED}"))),
        (Name::Rename, "", own(RENAME_USAGE)),
        (Name::Rename, "New", task(&["rename:t1:New"], format!("reply:{RENAMED}"))),
        (Name::Star, "", task(&["set_starred:t1:true"], format!("reply:{STARRED}"))),
        (Name::Star, "extra words", task(&["set_starred:t1:true"], format!("reply:{STARRED}"))),
        (Name::Unstar, "", task(&["set_starred:t1:false"], format!("reply:{UNSTARRED}"))),
        (Name::Run, "", seq(&["top_level", "task_at", "task_at", "offer_run:t1"])),
        (Name::Run, "ls", refuse(NO_SHELL)),
        (Name::Restart, "", task(&["restart_task:t1"], format!("reply:{RESTARTING}"))),
    ];
    for (name, args, want) in rows {
        let lookups = want.iter().filter(|c| *c == "task_at").count();
        let fake = Fake::new(false, &vec![Look::Task; lookups]);
        assert_eq!(fake.run(name, args), want, "task place {name:?} {args:?}");
    }
    let top = |tail: &[&str]| with(&["top_level"], &seq(tail));
    let rows: Vec<(Name, &str, Vec<String>)> = vec![
        (Name::Tasks, "", with(&["top_level", "list_open", "queued"], &[list_reply()])),
        (Name::New, "x", top(&["start_task:x:false"])),
        (Name::New, "", top(&[&format!("reply:{NEW_USAGE}")])),
        (Name::Help, "", top(&["reply:HELP"])),
        (Name::Recover, "", top(&["list_recover"])),
        (Name::Status, "", top(&["reply:TASK_ONLY"])),
        (Name::Done, "", top(&["reply:TASK_ONLY"])),
        (Name::Archive, "", top(&["reply:TASK_ONLY"])),
        (Name::Reopen, "", top(&["reply:TASK_ONLY"])),
        (Name::Stop, "", top(&["reply:TASK_ONLY"])),
        (Name::Esc, "", top(&["reply:TASK_ONLY"])),
        (Name::Rename, "New", top(&["reply:TASK_ONLY"])),
        (Name::Star, "", top(&["reply:TASK_ONLY"])),
        (Name::Unstar, "", top(&["reply:TASK_ONLY"])),
        (Name::Run, "", top(&["reply:TASK_ONLY"])),
        (Name::Restart, "", top(&["reply:TASK_ONLY"])),
    ];
    for (name, args, want) in rows {
        assert_eq!(Fake::new(true, &[]).run(name, args), want, "top level {name:?} {args:?}");
    }
    let nobody = |tail: &[&str]| with(&["top_level", "task_at"], &seq(tail));
    let rows: Vec<(Name, &str, Vec<String>)> = vec![
        (Name::Tasks, "", with(&["top_level", "task_at", "list_open", "queued"], &[list_reply()])),
        (Name::New, "x", nobody(&["start_task:x:true"])),
        (Name::New, "", nobody(&[&format!("reply:{NEW_USAGE}")])),
        (Name::Help, "", nobody(&["reply:HELP"])),
        (Name::Recover, "", nobody(&["list_recover"])),
        (Name::Status, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Done, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Archive, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Reopen, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Stop, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Esc, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Rename, "New", nobody(&["reply:TASK_ONLY"])),
        (Name::Star, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Unstar, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Run, "", nobody(&["reply:TASK_ONLY"])),
        (Name::Restart, "", nobody(&["reply:TASK_ONLY"])),
    ];
    for (name, args, want) in rows {
        assert_eq!(Fake::new(false, &[Look::Nobody]).run(name, args), want, "no task {name:?} {args:?}");
    }
}

#[test]
fn run_with_any_argument_answers_the_no_shell_line_and_runs_nothing() {
    for args in ["ls", "rm -rf /", "x y z", SECRET] {
        let got = Fake::new(false, &[Look::Task]).run(Name::Run, args);
        assert_eq!(got, seq(&["top_level", "task_at", &format!("reply:{NO_SHELL}")]), "{args}");
    }
}

#[test]
fn run_alone_offers_the_menu_card_of_the_task_of_the_place() {
    let got = Fake::new(false, &[Look::Task, Look::Task]).run(Name::Run, "");
    assert_eq!(got, seq(&["top_level", "task_at", "task_at", "offer_run:t1"]));
}

#[test]
fn delete_and_purge_are_not_commands() {
    for text in ["/delete", "/delete t1", "/purge", "/purge --yes", "/DELETE@bot", "/Purge"] {
        assert_eq!(parse_command(text, Some("bot")), Command::Unknown, "{text}");
        assert!(!passes_to_claude(text, Some("bot")), "{text}");
    }
}

#[test]
fn a_command_runs_only_in_the_place_kind_that_owns_it() {
    let all = [
        Name::Tasks,
        Name::New,
        Name::Help,
        Name::Status,
        Name::Done,
        Name::Archive,
        Name::Reopen,
        Name::Stop,
        Name::Esc,
        Name::Rename,
        Name::Star,
        Name::Unstar,
        Name::Run,
        Name::Restart,
    ];
    for name in all {
        let refused = |c: &[String], w: &str| c.last().is_some_and(|l| l == &format!("reply:{w}")) && c.len() <= 3;
        if name.topic_only() {
            let in_top = Fake::new(true, &[]).run(name, "x");
            let in_none = Fake::new(false, &[Look::Nobody]).run(name, "x");
            assert!(refused(&in_top, "TASK_ONLY") && refused(&in_none, "TASK_ONLY"), "{name:?}");
        } else {
            let in_task = Fake::new(false, &[Look::Task]).run(name, "x");
            assert!(refused(&in_task, "TOP_ONLY"), "{name:?}");
        }
    }
}

#[test]
fn a_command_in_a_place_with_no_task_runs_as_at_the_top_level_or_is_refused() {
    let got = Fake::new(false, &[Look::Nobody]).run(Name::New, "first prompt");
    assert_eq!(got, seq(&["top_level", "task_at", "start_task:first prompt:true"]));
    let got = Fake::new(false, &[Look::Nobody]).run(Name::Done, "");
    assert_eq!(got, seq(&["top_level", "task_at", "reply:TASK_ONLY"]));
}

#[test]
fn done_and_archive_keep_the_work_in_flight_refusal_and_change_nothing_else() {
    for (name, call) in [(Name::Done, "complete:t1"), (Name::Archive, "archive:t1")] {
        let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the refusal is set on the fake
        fake.changed = Err(AppError::Working);
        assert_eq!(fake.run(name, ""), seq(&["top_level", "task_at", "task_at", call, &format!("reply:{WORKING}")]));
        let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the refusal is set on the fake
        fake.changed = Err(AppError::InvalidTransition);
        assert_eq!(fake.run(name, "").last().unwrap(), &format!("reply:{IS_ARCHIVED}"));
    }
}

#[test]
fn stop_and_esc_use_their_own_cases_and_no_other_stop_path() {
    let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the answer is set on the fake
    fake.changed = Ok(false);
    let got = fake.run(Name::Stop, "");
    assert_eq!(got, seq(&["top_level", "task_at", "task_at", "stop:t1", &format!("reply:{NOT_RUNNING_STOP}")]));
    let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the answer is set on the fake
    fake.esc = Err(AppError::RecoveryRequired);
    let got = fake.run(Name::Esc, "");
    assert_eq!(got, seq(&["top_level", "task_at", "task_at", "esc:t1", &format!("reply:{RECOVER}")]));
}

#[test]
fn star_and_unstar_make_one_call_and_never_stop_archive_or_delete() {
    for (name, call, ok) in
        [(Name::Star, "set_starred:t1:true", STARRED), (Name::Unstar, "set_starred:t1:false", UNSTARRED)]
    {
        let got = Fake::new(false, &[Look::Task, Look::Task]).run(name, "");
        assert_eq!(got, seq(&["top_level", "task_at", "task_at", call, &format!("reply:{ok}")]), "{name:?}");
    }
}

#[test]
fn a_star_that_fails_says_so_and_a_failed_unstar_too() {
    for (name, want) in [(Name::Star, STAR_FAILED), (Name::Unstar, UNSTAR_FAILED)] {
        let fake = Fake { star: Err(AppError::Storage), ..Fake::new(false, &[Look::Task, Look::Task]) };
        assert_eq!(fake.run(name, "").last().map(String::as_str), Some(format!("reply:{want}").as_str()), "{name:?}");
    }
}

#[test]
fn done_says_the_hint_only_when_the_task_changed() {
    let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the outcome is set once
    fake.changed = Ok(false);
    let got = fake.run(Name::Done, "");
    assert_eq!(got.last().map(String::as_str), Some(format!("reply:{ALREADY_DONE}").as_str()));
    assert!(!got.iter().any(|c| c.contains(DONE_HINT)));
}

#[test]
fn status_names_restart_for_a_stopped_open_task_and_reopen_for_a_finished_one() {
    let line = |lifecycle, runtime, recovery| {
        let mut task = record(1, "t"); // no-mut: fields are set once
        (task.lifecycle, task.runtime, task.recovery) = (lifecycle, runtime, recovery);
        let mut fake = Fake::new(false, &[Look::Task, Look::Task]); // no-mut: the task is set once
        fake.task = task;
        fake.run(Name::Status, "").pop().unwrap_or_default()
    };
    let (open, none, ok) = (Lifecycle::Open, Runtime::None, Recovery::None);
    assert!(line(open, none, ok).ends_with(STATUS_RESTART));
    assert!(line(open, Runtime::Paused, ok).ends_with(STATUS_RESTART));
    assert!(!line(open, Runtime::Live, ok).contains("/restart"));
    assert!(!line(open, Runtime::Starting, ok).contains("/restart"));
    assert!(!line(open, none, Recovery::InterruptedWork).contains("/restart"));
    assert!(line(Lifecycle::Done, none, ok).ends_with(STATUS_REOPEN));
    assert!(line(Lifecycle::Archived, none, ok).ends_with(STATUS_REOPEN));
}
