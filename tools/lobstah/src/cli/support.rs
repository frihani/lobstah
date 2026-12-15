//! Attach and lifecycle helpers shared with other commands.

use std::io::Write;
use std::process::{ExitCode, ExitStatus};

use serde_json::{Value, json};

use super::Failure;
use super::dispatch::call;
use crate::daemon::Settings;
use crate::output;
use lobstah_core::ids::{SessionName, TaskId};

/// Runs `tmux attach` to the session in `result` and waits. On success it prints how to come back.
pub(crate) fn attach_and_hint(result: &Value, out: &mut impl Write) -> Result<ExitCode, Failure> {
    let name = SessionName::parse(result["tmux_session"].as_str().unwrap_or_default())?;
    let socket = Settings::resolve(|n| std::env::var(n).ok()).tmux_socket;
    let Some(args) = attach_args(&socket, &name) else {
        return Err("the tmux socket is not usable".into());
    };
    let status = std::process::Command::new("tmux").args(args).status()?;
    check_status(status)?;
    let id = TaskId::parse(result["task_id"].as_str().unwrap_or_default())?;
    output::line(out, "")?;
    output::line(out, &hint_line(id.short_id().as_str()))?;
    Ok(ExitCode::SUCCESS)
}

/// The line that names the command to return to a task.
pub(crate) fn hint_line(short: &str) -> String {
    format!("To come back to this task later: lobstah attach {short}")
}

/// A tmux exit status is a success or a one-line failure.
pub(crate) fn check_status(status: ExitStatus) -> Result<(), Failure> {
    if status.success() { Ok(()) } else { Err(format!("tmux attach failed: {status}").into()) }
}

/// Attach needs a terminal, so it never hangs when input is a pipe.
pub(crate) fn attach_check(terminal: bool) -> Result<(), Failure> {
    if terminal { Ok(()) } else { Err("attach needs a terminal".into()) }
}

/// The tmux arguments that attach to one session by exact name. `None` when the socket has `#`.
pub(super) fn attach_args(socket: &str, name: &SessionName) -> Option<Vec<String>> {
    if socket.is_empty() || socket.contains('#') {
        return None;
    }
    Some(["-L", socket, "attach-session", "-t", &format!("={name}")].iter().map(|s| (*s).to_owned()).collect())
}

#[derive(Clone, Copy)]
pub(crate) enum Verb {
    Done,
    Reopen,
    Archive,
}

pub(crate) fn finish(out: &mut impl Write, verb: Verb, selector: &str, force: bool) -> Result<(), Failure> {
    let method = match verb {
        Verb::Done => "task.complete",
        Verb::Reopen => "task.reopen",
        Verb::Archive => "task.archive",
    };
    let result = call(method, &json!({"selector": selector, "force": force}))?;
    for line in finish_lines(verb, &result) {
        output::line(out, &line)?;
    }
    Ok(())
}

/// The lines printed after a lifecycle action. A repeat prints one line.
pub(crate) fn finish_lines(verb: Verb, result: &Value) -> Vec<String> {
    let title = result["title"].as_str().unwrap_or("");
    let (repeat_key, repeat_word) = match verb {
        Verb::Done => ("already_done", "done"),
        Verb::Reopen => ("already_open", "open"),
        Verb::Archive => ("already_archived", "archived"),
    };
    if result[repeat_key].as_bool() == Some(true) {
        return vec![format!("{title} is already {repeat_word}.")];
    }
    match verb {
        Verb::Done => vec![format!("Done: {title}"), "  History is kept. `lobstah reopen` continues it.".to_owned()],
        Verb::Archive => {
            vec![format!("Archived: {title}"), "  History is kept. `lobstah reopen` continues it.".to_owned()]
        }
        Verb::Reopen => vec![format!("Reopened: {title}")],
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    #[test]
    fn the_hint_line_names_the_attach_command() {
        assert_eq!(hint_line("ab12cd"), "To come back to this task later: lobstah attach ab12cd");
    }

    #[test]
    fn a_zero_status_is_a_success() {
        assert!(check_status(ExitStatus::from_raw(0)).is_ok());
    }

    #[test]
    fn a_non_zero_status_is_a_one_line_failure() {
        let text = check_status(ExitStatus::from_raw(1 << 8)).unwrap_err().to_string();
        assert!(text.starts_with("tmux attach failed"));
        assert!(!text.contains('\n'));
    }
}
