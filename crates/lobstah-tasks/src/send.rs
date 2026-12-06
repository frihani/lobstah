//! `run_command`: types a chosen `! command` into the pane of a task. It starts no process and reads no output.

use crate::commands::MAX_OFFER;
use crate::errors::AppError;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::bang::typed_command_ok;
use lobstah_core::state::{Runtime, Turn};
use lobstah_core::task::Lifecycle;

/// Where the command text came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunSource {
    /// A line of the current offer. The text must equal one entry.
    Offer,
    /// Text the owner typed in a terminal. It passes the rules of an offered command.
    Typed,
}

impl Tasks {
    /// Types `! <command>` and Enter into the pane of the task. A paste changes no stored state: the hooks report the turn.
    ///
    /// The checks run in this order, under the lock of every state change: the task is open, its runtime is `LIVE`,
    /// its turn lets a prompt in (not `WORKING`, and not a question or a permission dialog), then the text.
    /// The error text never holds the command.
    ///
    /// # Errors
    ///
    /// Fails with the selector errors of `get_task`, [`AppError::TaskDone`], and [`AppError::InvalidInput`]
    /// for a task with no live session, a busy turn, a text that is not offered or not acceptable,
    /// and with [`AppError::Runtime`] when the paste fails.
    pub fn run_command(&self, selector: &str, command: &str, source: RunSource) -> Result<TaskRecord, AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        if task.lifecycle != Lifecycle::Open {
            return Err(AppError::TaskDone);
        }
        if task.runtime != Runtime::Live {
            return Err(AppError::InvalidInput("the task has no live Claude session to type into"));
        }
        match task.turn {
            Turn::Working => return Err(AppError::InvalidInput("Claude is working. Run the command when it waits")),
            Turn::Question | Turn::Permission => {
                return Err(AppError::InvalidInput("Claude waits for an answer in the terminal. Answer it first"));
            }
            Turn::New | Turn::Waiting | Turn::Error => {}
        }
        match source {
            RunSource::Offer => {
                let (_, offered) = self.task_commands(task.id.as_str(), Some(MAX_OFFER))?;
                if !offered.iter().any(|c| c == command) {
                    return Err(AppError::InvalidInput("the command is no longer offered"));
                }
            }
            RunSource::Typed => {
                if !typed_command_ok(command) {
                    return Err(AppError::InvalidInput("the command text is not accepted"));
                }
            }
        }
        self.tmux.send_line(&task.tmux_session, &format!("! {command}"))?;
        Ok(task)
    }
}
