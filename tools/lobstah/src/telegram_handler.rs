//! The Telegram use cases behind the neutral handler: a task from a text, the text to a task, the fixed replies.
//!
//! Every reply is a fixed line, queued in the outbox and never sent here. One update gets at most one reply.
//! The incoming text goes only to the task use cases. No log line or reply holds it, an error text or a path.
//! The use cases take the task guard themselves, and no call here holds it while the daemon waits.

use std::sync::{Arc, Mutex, PoisonError};

use lobstah_core::ids::TaskId;
use lobstah_core::input::{Route, text_ok};
use lobstah_database::SqliteStore;
use lobstah_tasks::{AppError, FirstPrompt, Log, NewTask, Sent};

use crate::daemon::State;
use crate::telegram_outbox::Notify;

/// The thread id Telegram gives the General topic. A reply there names it.
pub(crate) const GENERAL: i64 = 1;
/// The thread id of a reply row that has no thread: Telegram gets no `message_thread_id` (General).
const NO_THREAD: i64 = 0;

pub const NO_TASK: &str = "This topic has no task.";
pub const UNSUPPORTED: &str = "Lobstah reads text messages only for now.";
pub const QUEUED: &str = "Claude is busy. Your message is queued.";
pub const CONTROL: &str = "That message has characters Lobstah cannot send to Claude. Nothing was sent.";
pub const EMPTY: &str = "That message is empty. Nothing was sent.";
pub const TOO_LONG: &str = "That message is too long. Nothing was sent.";
pub const FULL: &str = "This task has too many queued messages. Nothing was sent.";
pub use lobstah_chat::commands::RECOVER;
pub const NOT_RUNNING: &str = "Claude is not running for this task. Nothing was sent.";
pub const RESTARTING: &str = "Restarting Claude for this task.";
pub const RESTART_FAILED: &str =
    "Could not restart Claude for this task. Your message is saved. Send /restart to try again.";
pub const PASTE_FAILED: &str = "The message did not reach Claude. It stays queued.";
pub const NOT_STORED: &str = "Your message was not stored. Send it again.";
pub const PASTE_LOST: &str = "The message did not reach Claude and was lost. Send it again.";
pub const UNCERTAIN: &str = "Delivery to Claude is uncertain. Check the terminal.";
pub const SEND_FAILED: &str = "Lobstah could not send that message to Claude.";
pub const START_FAILED: &str = "Lobstah could not start a task. Nothing was sent to Claude.";
pub const CLAUDE_START_FAILED: &str = "Lobstah could not start Claude for this task.";

/// Every fixed line, for the tests.
#[cfg(test)]
const ALL_LINES: [&str; 18] = [
    NO_TASK,
    UNSUPPORTED,
    QUEUED,
    CONTROL,
    EMPTY,
    TOO_LONG,
    FULL,
    RECOVER,
    NOT_RUNNING,
    RESTARTING,
    RESTART_FAILED,
    PASTE_FAILED,
    PASTE_LOST,
    UNCERTAIN,
    SEND_FAILED,
    CLAUDE_START_FAILED,
    START_FAILED,
    NOT_STORED,
];

/// Where a reply goes.
pub(crate) enum To<'a> {
    Thread(i64),
    Task(&'a TaskId),
}

pub struct Handler {
    pub state: Arc<State>,
    pub notify: Arc<Notify>,
    pub store: Arc<SqliteStore>,
    pub chat_id: i64,
    /// The working directory of a new task: `workspace.tasks` of the config. `None` when it is not set.
    pub cwd: Option<String>,
    pub log: Log,
    /// The direct calls of a card: the callback answer and the clearing of buttons.
    pub wire: Box<dyn crate::telegram_card::CardWire>,
    /// Asks `getMe` for the bot username. It runs at most once per command with an `@suffix`, until one call succeeds.
    pub me: Box<dyn Fn() -> Option<String> + Send + Sync>,
    /// The cached answer of `me`. Only a success is kept. After a failure the `@suffix` counts as another bot this time.
    pub bot_username: Mutex<Option<String>>,
}

/// The fixed line for a text the use case refused.
pub fn refusal_line(text: &str) -> &'static str {
    if text.trim().is_empty() {
        EMPTY
    } else if !text_ok(text, usize::MAX) {
        CONTROL
    } else if text.len() > lobstah_tasks::TURN_TEXT_MAX {
        TOO_LONG
    } else {
        FULL
    }
}

/// The line for an `InvalidInput` of `create_with_prompt`: a text refusal, or a failed create check.
pub fn new_task_line(text: &str) -> &'static str {
    if text_ok(text, lobstah_tasks::TURN_TEXT_MAX) { START_FAILED } else { refusal_line(text) }
}

impl Handler {
    pub(crate) fn say(&self, to: &To<'_>, line: &str) {
        let queued = match to {
            To::Thread(thread) => self.notify.reply(if *thread == GENERAL { NO_THREAD } else { *thread }, line),
            To::Task(id) => self.notify.say(id, line),
        };
        if !queued {
            (self.log)("telegram: a reply could not be queued");
        }
    }

    /// Makes the task and queues the text as its first prompt. It never waits: the settled start path pastes it and queues the receipt.
    /// A failure at request time gets one fixed line. A session that never reports `SessionStart` is left to `sync` and recovery.
    /// With `adopt` the task takes over that existing topic, and every reply goes to it.
    pub(crate) fn new_task_in(&self, text: &str, adopt: Option<i64>) {
        let general = To::Thread(adopt.unwrap_or(GENERAL));
        let Some(cwd) = self.cwd.clone() else {
            (self.log)("telegram: no task made: workspace.tasks is not set");
            return self.say(&general, START_FAILED);
        };
        let input = NewTask { origin: "telegram".to_owned(), cwd, launch_args: Vec::new(), adopt_session_id: None };
        let made = match adopt {
            Some(thread) => self.state.tasks().create_adopting(&input, text, "telegram", thread),
            None => self.state.tasks().create_with_prompt(&input, text, "telegram"),
        };
        match made {
            Ok((_, FirstPrompt::Queued)) => {}
            Ok((made, FirstPrompt::NotQueued)) => {
                (self.log)(&format!("telegram: task {} has no queued prompt", made.task_id));
                self.say(&To::Task(&made.task_id), NOT_STORED);
            }
            Err(AppError::InvalidInput(_)) => self.say(&general, new_task_line(text)),
            Err(_) => {
                (self.log)("telegram: no task made: the task could not be created");
                self.say(&general, CLAUDE_START_FAILED);
            }
        }
    }

    /// Sends the text with source `telegram`. An injection gets its receipt from the use case, so it says nothing here.
    pub(crate) fn deliver(&self, selector: &str, text: &str, to: &To<'_>) {
        let line = match self.state.tasks().send_input(selector, text, "telegram") {
            Ok(Sent::Injected) => return,
            Ok(Sent::Queued { .. } | Sent::QueuedWithError { .. }) => QUEUED.to_owned(),
            Ok(Sent::PasteFailed { .. }) => PASTE_FAILED.to_owned(),
            Ok(Sent::Lost) => PASTE_LOST.to_owned(),
            Ok(Sent::Refused(Route::NeedsReopen)) => return self.reopen_card(selector, text, to),
            Ok(Sent::Refused(Route::NeedsRecovery)) => RECOVER.to_owned(),
            Ok(Sent::Refused(Route::ResumeThenInject)) => self.restart_with(selector, text),
            Ok(Sent::Refused(_)) => NOT_RUNNING.to_owned(),
            Err(AppError::InvalidInput(_)) => refusal_line(text).to_owned(),
            Err(AppError::NotFound) => NO_TASK.to_owned(),
            Err(AppError::Runtime) => UNCERTAIN.to_owned(),
            Err(_) => SEND_FAILED.to_owned(),
        };
        self.say(to, &line);
    }
}

impl Handler {
    /// Queues the text and resumes the stored session. The settled start delivery pastes it. The reply never holds the text or the error.
    fn restart_with(&self, selector: &str, text: &str) -> String {
        let done = self.state.tasks().resume_with_input(selector, text, "telegram");
        restart_line(&done, text).to_owned()
    }
}

/// The fixed line for the result of `resume_with_input`.
fn restart_line(done: &Result<Sent, AppError>, text: &str) -> &'static str {
    match done {
        Ok(Sent::Queued { .. }) => RESTARTING,
        Ok(Sent::QueuedWithError { .. }) => RESTART_FAILED,
        Ok(Sent::Lost) => NOT_STORED,
        Ok(Sent::Refused(Route::NeedsRecovery)) => RECOVER,
        Ok(_) => NOT_RUNNING,
        Err(AppError::InvalidInput(_)) => refusal_line(text),
        Err(AppError::NotFound) => NO_TASK,
        Err(_) => SEND_FAILED,
    }
}

impl Handler {
    /// The bot username, asked from `getMe` only when the command word of `text` has an `@`.
    pub(crate) fn username(&self, text: &str) -> Option<String> {
        let word = text.split_whitespace().next().unwrap_or_default();
        if !word.starts_with('/') || !word.contains('@') {
            return None;
        }
        cached_or_ask(&self.bot_username, &*self.me)
    }
}

/// The cached name, or one fresh ask. A success is stored. No lock is held during the ask.
fn cached_or_ask(cache: &Mutex<Option<String>>, ask: &dyn Fn() -> Option<String>) -> Option<String> {
    if let Some(name) = cache.lock().unwrap_or_else(PoisonError::into_inner).clone() {
        return Some(name);
    }
    let name = ask()?;
    *cache.lock().unwrap_or_else(PoisonError::into_inner) = Some(name.clone());
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusal_line_names_the_cause_and_never_the_text() {
        assert_eq!(refusal_line(""), EMPTY);
        assert_eq!(refusal_line("  \n"), EMPTY);
        assert_eq!(refusal_line("a\u{7}b"), CONTROL);
        assert_eq!(refusal_line("a\u{1b}b"), CONTROL);
        assert_eq!(refusal_line(&"x".repeat(lobstah_tasks::TURN_TEXT_MAX + 1)), TOO_LONG);
        assert_eq!(refusal_line("fine"), FULL);
    }

    #[test]
    fn a_new_task_refusal_names_the_text_only_when_the_text_is_bad() {
        assert_eq!(new_task_line("fine"), START_FAILED);
        assert_eq!(new_task_line("  "), EMPTY);
        assert_eq!(new_task_line("a\u{7}b"), CONTROL);
        assert_eq!(new_task_line(&"x".repeat(lobstah_tasks::TURN_TEXT_MAX + 1)), TOO_LONG);
    }

    #[test]
    fn a_failed_get_me_is_asked_again_and_a_success_is_kept() {
        use std::cell::Cell;
        let calls = Cell::new(0_u32);
        let ask = || {
            calls.set(calls.get() + 1);
            (calls.get() > 1).then(|| "LobstahBot".to_owned())
        };
        let cache = Mutex::new(None);
        assert_eq!(cached_or_ask(&cache, &ask), None);
        assert_eq!(cached_or_ask(&cache, &ask), Some("LobstahBot".to_owned()));
        assert_eq!(cached_or_ask(&cache, &ask), Some("LobstahBot".to_owned()));
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_restart_gets_one_fixed_line_and_never_the_text() {
        let queued = Ok(Sent::Queued { pending: 1 });
        assert_eq!(restart_line(&queued, "hi"), "Restarting Claude for this task.");
        let failed = Ok(Sent::QueuedWithError { pending: 1 });
        assert_eq!(
            restart_line(&failed, "hi"),
            "Could not restart Claude for this task. Your message is saved. Send /restart to try again."
        );
        assert_eq!(restart_line(&Ok(Sent::Lost), "hi"), NOT_STORED);
        assert_eq!(restart_line(&Ok(Sent::Refused(Route::NeedsRecovery)), "hi"), RECOVER);
        assert_eq!(restart_line(&Err(AppError::InvalidInput("x")), "  "), EMPTY);
        assert_eq!(restart_line(&Err(AppError::InvalidInput("x")), "fine"), FULL);
        assert_eq!(restart_line(&Err(AppError::NotFound), "hi"), NO_TASK);
        assert_eq!(restart_line(&Err(AppError::Storage), "hi"), SEND_FAILED);
    }

    #[test]
    fn the_start_failed_line_is_not_confused_with_the_missing_config_line() {
        assert_ne!(START_FAILED, CLAUDE_START_FAILED);
    }

    #[test]
    fn the_fixed_lines_have_no_em_dash_and_are_short() {
        for line in ALL_LINES {
            assert!(
                !line.contains('\u{2014}') && line.split('.').all(|s| s.split_whitespace().count() <= 20),
                "{line}"
            );
        }
    }
}
