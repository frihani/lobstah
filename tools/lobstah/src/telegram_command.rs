//! Slash commands from Telegram (SPEC 28 to 31). The dispatch and the neutral lines are in `lobstah_chat::commands`.
//!
//! This file holds the Telegram words, and the use cases the commands call, as `Cases` over `Handler`.
//! `/delete`, `/purge`, a free-text `/run` and permission changes have no arm and never go to Claude.
//! Other slash text in a task topic goes to Claude as typed (decision 31).

use lobstah_chat::commands::{Cases, Words};
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::surface::SurfaceRef;
use lobstah_tasks::{AppError, EscOutcome, Force, TaskRecord};

use crate::telegram_flows::{thread_of, to};
use crate::telegram_handler::{GENERAL, Handler, NO_TASK, To};

pub const UNKNOWN: &str = "Unknown command. Send /help in General for the list.";
pub const TOPIC_ONLY: &str = "That command works in a task topic only.";
pub const GENERAL_ONLY: &str = "That command works in General only.";
pub const HELP: &str = "General: /tasks, /new <prompt>, /recover, /help. Task topic: /status, /done, /archive, /reopen, /stop, /esc, /rename <title>, /star, /unstar, /run, /recover, /restart.";
/// The log line when the task lookup of a place fails.
pub const LOOKUP_FAILED: &str = "the topic lookup failed";

/// The words the commands take from this channel.
pub const WORDS: Words =
    Words { task_only: TOPIC_ONLY, top_only: GENERAL_ONLY, help: HELP, no_task: NO_TASK, lookup_failed: LOOKUP_FAILED };

/// The thread id the Bot API takes for a reply in General: none.
const GENERAL_REPLY: i64 = 0;

impl Handler {
    /// Sends text that has passed redaction part by part. A task topic gets no reply here: `/tasks` runs in General.
    pub(crate) fn say_redacted(&self, to: &To<'_>, text: &Outgoing) {
        let queued = match to {
            To::Thread(thread) => self.notify.reply_out(if *thread == GENERAL { GENERAL_REPLY } else { *thread }, text),
            To::Task(_) => false,
        };
        if !queued {
            (self.log)("telegram: a reply could not be queued");
        }
    }
}

impl Cases for Handler {
    fn list_open(&self) -> Result<Vec<TaskRecord>, AppError> {
        self.state.tasks().list_tasks(false)
    }

    fn queued(&self, task: &TaskRecord) -> usize {
        self.state.tasks().pending_inputs(task).unwrap_or(0)
    }

    fn get(&self, selector: &str) -> Result<TaskRecord, AppError> {
        self.state.tasks().get_task(selector)
    }

    fn complete(&self, task: &str) -> Result<bool, AppError> {
        self.state.tasks().complete_task(task, Force::No).map(|m| m.changed)
    }

    fn archive(&self, task: &str) -> Result<bool, AppError> {
        self.state.tasks().archive_task(task, Force::No).map(|m| m.changed)
    }

    fn reopen_task(&self, task: &str) -> Result<bool, AppError> {
        self.state.tasks().reopen_task(task).map(|m| m.changed)
    }

    fn stop(&self, task: &str) -> Result<bool, AppError> {
        self.state.tasks().stop_report(task).map(|(_, stopped)| stopped)
    }

    fn esc(&self, task: &str) -> Result<EscOutcome, AppError> {
        self.state.tasks().esc_task(task, false)
    }

    fn rename(&self, task: &str, title: &str) -> Result<(), AppError> {
        self.state.tasks().rename_task(task, title).map(|_| ())
    }

    fn set_starred(&self, task: &str, on: bool) -> Result<(), AppError> {
        self.state.tasks().set_starred(task, on, &crate::timefmt::now_rfc3339()).map(|_| ())
    }

    fn restart_task(&self, task: &str) -> Result<bool, AppError> {
        self.state.tasks().attach_task(task, false).map(|a| a.resumed)
    }

    fn offer_run(&self, at: &SurfaceRef, task: &str) {
        if let Some(thread) = thread_of(at) {
            self.run_menu(&to(at), thread, task);
        }
    }

    fn offer_recover(&self, at: &SurfaceRef, task: &str) {
        if let Some(thread) = thread_of(at) {
            self.recover_card(&to(at), thread, task);
        }
    }

    fn list_recover(&self, at: &SurfaceRef) {
        self.recover_list(&to(at));
    }

    fn reply_out(&self, at: &SurfaceRef, text: &Outgoing) {
        self.say_redacted(&to(at), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telegram_handler::{NOT_RUNNING, UNCERTAIN};

    /// The neutral lines have this assertion in `lobstah_chat::commands`.
    #[test]
    fn the_fixed_lines_are_short_and_plain() {
        for line in [UNKNOWN, TOPIC_ONLY, GENERAL_ONLY, HELP, NO_TASK, NOT_RUNNING, UNCERTAIN] {
            assert!(!line.contains('\u{2014}') && !line.contains('\u{b7}'), "{line}");
            assert!(line.split(['.', ':']).all(|s| s.split_whitespace().count() <= 20), "{line}");
        }
    }

    #[test]
    fn the_words_are_the_channel_lines() {
        assert_eq!((WORDS.task_only, WORDS.top_only, WORDS.help), (TOPIC_ONLY, GENERAL_ONLY, HELP));
        assert_eq!((WORDS.no_task, WORDS.lookup_failed), (NO_TASK, "the topic lookup failed"));
    }
}
