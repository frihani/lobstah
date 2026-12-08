//! `/restart` in a task topic (Go `telegramRestart`). It calls `attach_task`, which never stops a runtime.

use lobstah_core::task::Lifecycle;
use lobstah_tasks::AppError;

use crate::telegram_handler::{Handler, To};

pub const RESTARTING: &str = "Restarting Claude. Send an instruction when it is up.";
pub const RUNNING: &str = "Claude is already running for this task.";
pub const DONE_LINE: &str = "This task is done. Send /reopen to open it again.";
pub const ARCHIVED_LINE: &str = "This task is archived. Send /reopen to open it again.";
pub const FAILED_LINE: &str = "Could not restart Claude for this task.";

#[cfg(test)]
pub(crate) const ALL: [&str; 5] = [RESTARTING, RUNNING, DONE_LINE, ARCHIVED_LINE, FAILED_LINE];

/// What `/restart` sends for one `attach_task` result. `Ok(true)` means this call started a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Restart {
    Say(&'static str),
    Finished,
    RecoverCard,
}

pub(crate) fn restart_reply(done: &Result<bool, AppError>) -> Restart {
    match done {
        Ok(true) => Restart::Say(RESTARTING),
        Ok(false) => Restart::Say(RUNNING),
        Err(AppError::TaskDone) => Restart::Finished,
        Err(AppError::RecoveryRequired) => Restart::RecoverCard,
        Err(_) => Restart::Say(FAILED_LINE),
    }
}

impl Handler {
    pub(crate) fn restart(&self, to: &To<'_>, thread: i64, id: &str) {
        let tasks = self.state.tasks();
        match restart_reply(&tasks.attach_task(id, false).map(|a| a.resumed)) {
            Restart::Say(line) => self.say(to, line),
            Restart::RecoverCard => self.recover_card(to, thread),
            Restart::Finished => match tasks.get_task(id).map(|t| t.lifecycle) {
                Ok(Lifecycle::Archived) => self.say(to, ARCHIVED_LINE),
                Ok(_) => self.say(to, DONE_LINE),
                Err(_) => self.say(to, FAILED_LINE),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_attach_result_has_one_reply() {
        assert_eq!(restart_reply(&Ok(true)), Restart::Say(RESTARTING));
        assert_eq!(restart_reply(&Ok(false)), Restart::Say(RUNNING));
        assert_eq!(restart_reply(&Err(AppError::TaskDone)), Restart::Finished);
        assert_eq!(restart_reply(&Err(AppError::RecoveryRequired)), Restart::RecoverCard);
        assert_eq!(restart_reply(&Err(AppError::Runtime)), Restart::Say(FAILED_LINE));
        assert_eq!(restart_reply(&Err(AppError::NotFound)), Restart::Say(FAILED_LINE));
    }

    #[test]
    fn the_fixed_lines_are_short_and_plain() {
        for line in ALL {
            assert!(line.split_whitespace().count() <= 20, "{line}");
            assert!(!line.contains('\u{2014}') && !line.contains('\u{b7}'), "{line}");
        }
    }
}
