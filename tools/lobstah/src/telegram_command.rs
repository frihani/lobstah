//! Slash commands from Telegram (SPEC 28 to 31). Each command calls the same use case as the CLI.
//!
//! One command gets at most one fixed reply. No reply holds the argument, a title or a command line.
//! A slash text that is not a known command is never sent to Claude: the spec lists no pass through.
//! `/delete`, `/purge`, a free-text `/run` and permission changes have no arm here.

use lobstah_core::telegram::{Name, Outgoing};
use lobstah_tasks::{AppError, EscOutcome, Force, TaskRecord};

use crate::telegram_handler::{GENERAL, Handler, NO_TASK, To};

pub const UNKNOWN: &str = "Unknown command. Send /help in General for the list.";
pub const NO_SHELL: &str = "There is no free-text shell. Use /run and tap a button.";
pub const RUN_NOT_BUILT: &str = "The run menu is not built yet.";
pub const TOPIC_ONLY: &str = "That command works in a task topic only.";
pub const GENERAL_ONLY: &str = "That command works in General only.";
pub const NEW_USAGE: &str = "Usage: /new followed by the first prompt.";
pub const RENAME_USAGE: &str = "Usage: /rename followed by the new title.";
pub const RENAMED: &str = "Task renamed.";
pub const RENAME_REFUSED: &str = "That title is not accepted. Nothing changed.";
pub const DONE: &str = "Task marked done.";
pub const ALREADY_DONE: &str = "This task is already done.";
pub const WORKING: &str = "Claude is working. Send /esc first. Nothing changed.";
pub const ARCHIVED_NOW: &str = "Task archived.";
pub const ALREADY_ARCHIVED: &str = "This task is already archived.";
pub const IS_ARCHIVED: &str = "This task is archived. Nothing changed.";
pub const REOPENED: &str = "Task reopened.";
pub const ALREADY_OPEN: &str = "This task is already open.";
pub const STOPPED: &str = "Claude stopped. The task stays open.";
pub const NOT_RUNNING_STOP: &str = "Claude was not running. The task stays open.";
pub const INTERRUPTED: &str = "Interrupted. Claude waits for your next message.";
pub const ESC_IDLE: &str = "Claude is not working. Esc did nothing.";
pub const ESC_FAILED: &str = "Esc did not reach Claude. Nothing changed.";
pub const FAILED: &str = "Lobstah could not do that. Nothing changed.";
pub const NO_OPEN_TASKS: &str = "No open tasks.";
pub const HELP: &str = "General: /tasks, /new <prompt>, /help. Task topic: /status, /done, /archive, /reopen, /stop, /esc, /rename <title>, /run.";

/// Most tasks one `/tasks` reply lists.
const LIST_MAX: usize = 20;
/// Most characters of one title in the list.
const LIST_TITLE: usize = 40;

/// Every fixed line, for the tests.
#[cfg(test)]
const ALL: [&str; 29] = [
    UNKNOWN,
    NO_SHELL,
    RUN_NOT_BUILT,
    TOPIC_ONLY,
    GENERAL_ONLY,
    NEW_USAGE,
    RENAME_USAGE,
    RENAMED,
    RENAME_REFUSED,
    DONE,
    ALREADY_DONE,
    WORKING,
    ARCHIVED_NOW,
    ALREADY_ARCHIVED,
    IS_ARCHIVED,
    REOPENED,
    ALREADY_OPEN,
    STOPPED,
    NOT_RUNNING_STOP,
    INTERRUPTED,
    ESC_IDLE,
    ESC_FAILED,
    FAILED,
    NO_OPEN_TASKS,
    HELP,
    NO_TASK,
    crate::telegram_handler::NOT_RUNNING,
    crate::telegram_handler::RECOVER,
    crate::telegram_handler::UNCERTAIN,
];

impl Handler {
    /// Runs one known command. `thread` is `None` for General.
    pub(crate) fn command(&self, thread: Option<i64>, name: Name, args: &str) {
        let to = To::Thread(thread.unwrap_or(GENERAL));
        match (thread, name.topic_only()) {
            (Some(_), false) => return self.say(&to, GENERAL_ONLY),
            (None, true) => return self.say(&to, TOPIC_ONLY),
            _ => {}
        }
        match name {
            Name::Tasks => self.list_open(&to),
            Name::New if args.is_empty() => self.say(&to, NEW_USAGE),
            Name::New => self.new_task(args),
            Name::Help => self.say(&to, HELP),
            Name::Run if !args.is_empty() => self.say(&to, NO_SHELL),
            _ => self.topic_command(&to, thread.unwrap_or(GENERAL), name, args),
        }
    }

    fn topic_command(&self, to: &To<'_>, thread: i64, name: Name, args: &str) {
        let id = match self.store.telegram_task_of_thread(self.chat_id, thread) {
            Ok(Some(id)) => id,
            Ok(None) => return self.say(to, NO_TASK),
            Err(_) => return (self.log)("telegram: the topic lookup failed"),
        };
        let tasks = self.state.tasks();
        let line = match name {
            Name::Status => self.status_line(&id),
            Name::Done => match tasks.complete_task(&id, Force::No) {
                Ok(m) => if m.changed { DONE } else { ALREADY_DONE }.to_owned(),
                Err(e) => lifecycle_error(&e).to_owned(),
            },
            Name::Archive => match tasks.archive_task(&id, Force::No) {
                Ok(m) => if m.changed { ARCHIVED_NOW } else { ALREADY_ARCHIVED }.to_owned(),
                Err(e) => lifecycle_error(&e).to_owned(),
            },
            Name::Reopen => match tasks.reopen_task(&id) {
                Ok(m) => if m.changed { REOPENED } else { ALREADY_OPEN }.to_owned(),
                Err(_) => FAILED.to_owned(),
            },
            Name::Stop => match tasks.stop_report(&id) {
                Ok((_, true)) => STOPPED.to_owned(),
                Ok((_, false)) => NOT_RUNNING_STOP.to_owned(),
                Err(_) => FAILED.to_owned(),
            },
            Name::Esc => esc_line(&tasks.esc_task(&id, false)).to_owned(),
            Name::Rename if args.is_empty() => RENAME_USAGE.to_owned(),
            Name::Rename => match tasks.rename_task(&id, args) {
                Ok(_) => RENAMED.to_owned(),
                Err(AppError::InvalidInput(_)) => RENAME_REFUSED.to_owned(),
                Err(_) => FAILED.to_owned(),
            },
            _ => RUN_NOT_BUILT.to_owned(),
        };
        self.say(to, &line);
    }

    fn status_line(&self, id: &str) -> String {
        let tasks = self.state.tasks();
        let Ok(t) = tasks.get_task(id) else { return FAILED.to_owned() };
        let queued = tasks.pending_inputs(&t).unwrap_or(0);
        format!(
            "State {}. Turn {}. Runtime {}. Queued {queued}.",
            t.lifecycle.as_str(),
            t.turn.as_str(),
            t.runtime.as_str()
        )
    }

    /// The open tasks: short id, state, queued count and the title. The reply redacts the title.
    fn list_open(&self, to: &To<'_>) {
        let Ok(open) = self.state.tasks().list_tasks(false) else { return self.say(to, FAILED) };
        if open.is_empty() {
            return self.say(to, NO_OPEN_TASKS);
        }
        let mut lines: Vec<String> = open.iter().take(LIST_MAX).map(|t| self.list_line(t)).collect(); // no-mut: the overflow line is pushed below
        if open.len() > LIST_MAX {
            lines.push(format!("and {} more", open.len().saturating_sub(LIST_MAX)));
        }
        self.say(to, &lines.join("\n"));
    }

    fn list_line(&self, t: &TaskRecord) -> String {
        let queued = self.state.tasks().pending_inputs(t).unwrap_or(0);
        let title = list_title(&t.title);
        format!("{} {} {} queued {queued} {title}", t.short_id, t.runtime.as_str(), t.turn.as_str())
    }
}

/// The title as the list shows it: redacted first, then cut on a character boundary.
fn list_title(raw: &str) -> String {
    Outgoing::new(raw).as_str().chars().take(LIST_TITLE).collect()
}

fn lifecycle_error(e: &AppError) -> &'static str {
    match e {
        AppError::Working => WORKING,
        AppError::InvalidTransition => IS_ARCHIVED,
        _ => FAILED,
    }
}

fn esc_line(outcome: &Result<EscOutcome, AppError>) -> &'static str {
    match outcome {
        Ok(EscOutcome::Idle(_)) => ESC_IDLE,
        Ok(EscOutcome::Interrupted(_) | EscOutcome::Restarted(_)) => INTERRUPTED,
        Err(AppError::RecoveryRequired) => crate::telegram_handler::RECOVER,
        Err(AppError::InvalidInput(_)) => ESC_FAILED,
        Err(_) => FAILED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fixed_lines_are_short_and_plain() {
        for line in ALL {
            assert!(!line.contains('\u{2014}') && !line.contains('\u{b7}'), "{line}");
            assert!(line.split(['.', ':']).all(|s| s.split_whitespace().count() <= 20), "{line}");
        }
    }

    #[test]
    fn a_secret_cut_by_the_title_limit_never_shows() {
        let title = format!("{} ghp_{}", "f".repeat(29), "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6");
        let shown = list_title(&title);
        assert!(!shown.contains("ghp"), "{shown}");
        assert!(shown.starts_with(&"f".repeat(29)));
        assert!(shown.chars().count() <= LIST_TITLE);
    }

    #[test]
    fn a_plain_long_title_is_cut_to_the_limit() {
        assert_eq!(list_title(&"x".repeat(100)).chars().count(), LIST_TITLE);
        assert_eq!(list_title("short"), "short");
    }

    #[test]
    fn an_emoji_title_is_cut_on_a_character_boundary() {
        let shown = list_title(&"\u{1f980}".repeat(60));
        assert_eq!(shown.chars().count(), LIST_TITLE);
    }

    #[test]
    fn the_refusals_name_no_input() {
        assert_eq!(esc_line(&Err(AppError::InvalidInput("x"))), ESC_FAILED);
        assert_eq!(lifecycle_error(&AppError::Working), WORKING);
        assert_eq!(lifecycle_error(&AppError::InvalidTransition), IS_ARCHIVED);
        assert_eq!(lifecycle_error(&AppError::Storage), FAILED);
    }
}
