//! `lobstah attach`. With a task it attaches to that task. With no task it picks one (SPEC B2).

use std::io::{Read, Write};
use std::process::ExitCode;

use serde_json::{Value, json};

use super::entry::pick_on_terminal;
use super::select::Pick;
use crate::cli::{attach_and_hint, attach_check, call};
use crate::new_task::Terminal;
use crate::run_cmd::Usage;

type Failure = Box<dyn std::error::Error>;

/// The `task.attach` params for a pick. A done or archived task reopens (B2 rule 4). A cancel gives none.
pub(crate) fn request(picked: Option<&Value>) -> Option<Value> {
    let task = picked?;
    let reopen = !task["lifecycle"].as_str().unwrap_or("").eq_ignore_ascii_case("open");
    Some(json!({"selector": task["id"], "reopen": reopen}))
}

/// With no task named, the pick is offered only when stdin is a terminal. Else it is a usage error.
pub(crate) fn pick_allowed(task: &[String], terminal: bool) -> Result<(), Failure> {
    if task.is_empty() && !terminal {
        Err(Usage::new("name a task to attach to, or run attach in a terminal to pick one").into())
    } else {
        Ok(())
    }
}

/// Runs `attach`. It returns after tmux exits, on a cancel, or on an error.
pub fn run(
    task: &[String],
    reopen: bool,
    term: Terminal,
    io: (&mut impl Read, &mut impl Write),
) -> Result<ExitCode, Failure> {
    let (input, out) = io;
    let terminal = term.stdin;
    pick_allowed(task, terminal)?;
    let params = if task.is_empty() {
        let Some(params) = request(pick_on_terminal(Pick::Attach, &call, (&mut *input, &mut *out))?.as_ref()) else {
            return Ok(ExitCode::SUCCESS);
        };
        params
    } else {
        json!({"selector": task.join(" "), "reopen": reopen})
    };
    attach_check(terminal)?;
    attach_and_hint(&call("task.attach", &params)?, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(lifecycle: &str) -> Option<Value> {
        request(Some(&json!({"id": "t1", "lifecycle": lifecycle})))
    }

    #[test]
    fn b2_criterion_9_a_done_or_archived_pick_reopens() {
        assert_eq!(picked("done"), Some(json!({"selector": "t1", "reopen": true})));
        assert_eq!(picked("ARCHIVED"), Some(json!({"selector": "t1", "reopen": true})));
    }

    #[test]
    fn an_open_pick_does_not_reopen() {
        assert_eq!(picked("open"), Some(json!({"selector": "t1", "reopen": false})));
        assert_eq!(picked("OPEN"), Some(json!({"selector": "t1", "reopen": false})));
    }

    #[test]
    fn no_task_and_no_terminal_is_a_usage_error() {
        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(pick_allowed(&words(&[]), false).unwrap_err().is::<Usage>());
        assert!(pick_allowed(&words(&[]), true).is_ok());
        assert!(pick_allowed(&words(&["ab"]), false).is_ok());
    }

    #[test]
    fn b2_criterion_10_a_cancel_makes_no_request() {
        assert_eq!(request(None), None);
    }
}
