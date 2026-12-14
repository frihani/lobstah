//! `task.create`. An optional `initial_prompt` is queued as a desktop input of the new task.
//! The settled start delivery types it after `SessionStart`. The text is never logged or put in an error.

use super::*;
use lobstah_tasks::{Created, FirstPrompt};

#[derive(Deserialize)]
struct CreateParams {
    #[serde(default)]
    origin: String,
    cwd: String,
    #[serde(default)]
    launch_args: Vec<String>,
    #[serde(default)]
    initial_prompt: Option<String>,
    #[serde(default)]
    adopt_session_id: Option<String>,
}

pub(super) fn create_task_response(tasks: &Tasks, id: &str, params: &Value) -> Response {
    with(id, params, |p: CreateParams| {
        let input =
            NewTask { origin: p.origin, cwd: p.cwd, launch_args: p.launch_args, adopt_session_id: p.adopt_session_id };
        let prompt = p.initial_prompt.as_deref().filter(|t| !t.trim().is_empty());
        let made = match prompt {
            None => tasks.create_task(&input)?,
            Some(text) => {
                let (made, queued) = tasks.create_with_prompt(&input, text, "desktop")?;
                warn_if_lost(&made, queued, &crate::daemon::log_sink());
                made
            }
        };
        Ok(reply(&made))
    })
}

/// The task exists, so a retry would make a second one: the reply stays a success. The prompt text is never logged.
fn warn_if_lost(made: &Created, queued: FirstPrompt, log: &dyn Fn(&str)) {
    if queued == FirstPrompt::NotQueued {
        let short = lobstah_core::naming::short_id(&made.task_id);
        log(&format!("lobstah: task {short}: the first prompt could not be queued and is lost"));
    }
}

fn reply(made: &Created) -> Value {
    json!({"task_id": made.task_id.as_str(), "runtime_id": made.runtime_id.as_str(), "tmux_session": made.tmux_session.as_str()})
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_core::ids::{RuntimeId, SessionName, TaskId};
    use std::cell::RefCell;

    fn made() -> Created {
        Created {
            task_id: TaskId::from_bytes([7; 16]),
            runtime_id: RuntimeId::from_bytes([8; 16]),
            tmux_session: SessionName::parse("lb-x").unwrap(),
        }
    }

    #[test]
    fn a_lost_first_prompt_warns_once_with_the_short_id_and_no_text() {
        let lines = RefCell::new(Vec::new());
        let made = made();
        warn_if_lost(&made, FirstPrompt::NotQueued, &|l| lines.borrow_mut().push(l.to_owned()));
        let short = lobstah_core::naming::short_id(&made.task_id);
        assert_eq!(lines.borrow().len(), 1);
        assert!(lines.borrow()[0].contains(short.as_str()));
        assert_eq!(reply(&made)["task_id"], made.task_id.as_str());
    }

    #[test]
    fn a_queued_first_prompt_does_not_warn() {
        let lines = RefCell::new(Vec::new());
        warn_if_lost(&made(), FirstPrompt::Queued, &|l| lines.borrow_mut().push(l.to_owned()));
        assert!(lines.borrow().is_empty());
    }
}
