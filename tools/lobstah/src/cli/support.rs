//! Attach and lifecycle helpers shared with other commands.

use std::io::Write;
use std::os::unix::process::CommandExt;

use serde_json::{Value, json};

use super::Failure;
use super::dispatch::call;
use crate::daemon::Settings;
use crate::output;
use lobstah_core::ids::SessionName;

/// Replaces this process with `tmux attach` to the session in `result`. It returns only on failure.
pub(crate) fn exec_attach(result: &Value) -> Failure {
    let name = match SessionName::parse(result["tmux_session"].as_str().unwrap_or_default()) {
        Ok(name) => name,
        Err(e) => return e.into(),
    };
    let socket = Settings::resolve(|n| std::env::var(n).ok()).tmux_socket;
    match attach_args(&socket, &name) {
        Some(args) => std::process::Command::new("tmux").args(args).exec().into(),
        None => "the tmux socket is not usable".into(),
    }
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
