//! `/restart` in a task place. It calls the attach use case, which never stops a runtime.

use lobstah_tasks::AppError;

pub const RESTARTING: &str = "Restarting Claude. Send an instruction when it is up.";
pub const RUNNING: &str = "Claude is already running for this task.";
pub const DONE_LINE: &str = "This task is done. Send /reopen to open it again.";
pub const ARCHIVED_LINE: &str = "This task is archived. Send /reopen to open it again.";
pub const FAILED_LINE: &str = "Could not restart Claude for this task.";

#[cfg(test)]
pub(crate) const ALL: [&str; 5] = [RESTARTING, RUNNING, DONE_LINE, ARCHIVED_LINE, FAILED_LINE];

/// What `/restart` sends for one attach result. `Ok(true)` means this call started a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Restart {
    Say(&'static str),
    Finished,
    RecoverCard,
}

pub(crate) const fn restart_reply(done: &Result<bool, AppError>) -> Restart {
    match done {
        Ok(true) => Restart::Say(RESTARTING),
        Ok(false) => Restart::Say(RUNNING),
        Err(AppError::TaskDone) => Restart::Finished,
        Err(AppError::RecoveryRequired) => Restart::RecoverCard,
        Err(_) => Restart::Say(FAILED_LINE),
    }
}
