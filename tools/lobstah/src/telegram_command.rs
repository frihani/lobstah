//! Slash commands from Telegram (SPEC 28 to 31). Each command calls the same use case as the CLI.
//!
//! One command gets at most one fixed reply. No reply holds the argument, a title or a command line.
//! `/delete`, `/purge`, a free-text `/run` and permission changes have no arm here and never go to Claude.
//! Other slash text in a task topic goes to Claude as typed (`telegram_unlinked`, decision 31).

use lobstah_core::channel::surface::SurfaceRef;
use lobstah_core::channel::{Name, Outgoing};
use lobstah_tasks::ChannelSurfaces;
use lobstah_tasks::{AppError, EscOutcome, Force, TaskRecord};
use lobstah_telegram::ids;

use crate::telegram_flows::thread_of;
use crate::telegram_handler::{GENERAL, Handler, NO_TASK, To};

pub const UNKNOWN: &str = "Unknown command. Send /help in General for the list.";
pub const NO_SHELL: &str = "There is no free-text shell. Use /run and tap a button.";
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
pub const HELP: &str = "General: /tasks, /new <prompt>, /recover, /help. Task topic: /status, /done, /archive, /reopen, /stop, /esc, /rename <title>, /run, /recover, /restart.";

/// Most tasks one `/tasks` reply lists.
const LIST_MAX: usize = 20;
/// The thread id the Bot API takes for a reply in General: none.
const GENERAL_REPLY: i64 = 0;
/// Most characters of one title in the list.
const LIST_TITLE: usize = 40;

/// Every fixed line, for the tests.
#[cfg(test)]
const ALL: [&str; 28] = [
    UNKNOWN,
    NO_SHELL,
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
    /// Runs one known command in the place `at`. General has no thread.
    pub(crate) fn command(&self, at: &SurfaceRef, name: Name, args: &str) {
        let thread = thread_of(at);
        let to = To::Thread(thread.unwrap_or(GENERAL));
        let Some(unlinked) = self.unlinked(thread) else { return };
        let outside = thread.is_none() || unlinked;
        if name == Name::Recover {
            return self.recover_command(thread, unlinked);
        }
        match (outside, name.topic_only()) {
            (false, false) => return self.say(&to, GENERAL_ONLY),
            (true, true) => return self.say(&to, TOPIC_ONLY),
            _ => {}
        }
        match name {
            Name::Tasks => self.list_open(&to),
            Name::New if args.is_empty() => self.say(&to, NEW_USAGE),
            Name::New => self.new_task_in(args, thread.filter(|_| unlinked)),
            Name::Help => self.say(&to, HELP),
            Name::Run if !args.is_empty() => self.say(&to, NO_SHELL),
            _ => self.topic_command(&to, thread.unwrap_or(GENERAL), name, args),
        }
    }

    fn topic_command(&self, to: &To<'_>, thread: i64, name: Name, args: &str) {
        let id = match self.store.task_of_thread(&ids::surface(self.chat_id, thread)) {
            Ok(Some(id)) => id,
            Ok(None) => return self.say(to, NO_TASK),
            Err(_) => return (self.log)("telegram: the topic lookup failed"),
        };
        if name == Name::Run {
            return self.run_menu(to, thread, &id);
        }
        if name == Name::Restart {
            return self.restart(to, thread, &id);
        }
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
            _ => return,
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
        let mut lines: Vec<Outgoing> = open.iter().take(LIST_MAX).map(|t| self.list_line(t)).collect(); // no-mut: the overflow line is pushed below
        if open.len() > LIST_MAX {
            lines.push(Outgoing::new(&format!("and {} more", open.len().saturating_sub(LIST_MAX))));
        }
        self.say_redacted(to, &Outgoing::lines(&lines));
    }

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

    /// One line, redacted on its own. The line holds an id first, so a key at the end of a title has no value to take.
    fn list_line(&self, t: &TaskRecord) -> Outgoing {
        let queued = self.state.tasks().pending_inputs(t).unwrap_or(0);
        let title = list_title(&t.title);
        task_line(&t.short_id.to_string(), &format!("{} {}", t.runtime.as_str(), t.turn.as_str()), queued, &title)
    }
}

fn task_line(short_id: &str, state: &str, queued: usize, title: &str) -> Outgoing {
    Outgoing::new(&format!("{short_id} {state} queued {queued} {title}"))
}

/// The title as the list shows it: redacted first, then cut on a character boundary.
pub(crate) fn list_title(raw: &str) -> String {
    Outgoing::new(raw).as_str().chars().take(LIST_TITLE).collect()
}

pub(crate) fn lifecycle_error(e: &AppError) -> &'static str {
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
    fn a_title_that_ends_in_a_key_does_not_take_the_next_id() {
        let keys = ["password:", "secret=", "api_key:", "authorization:"];
        for key in keys {
            let titles = [format!("deploy {key}"), String::from("second job"), String::from("third job")];
            let ids = ["a1b2c3", "d4e5f6", "c7d8e9"];
            let lines: Vec<Outgoing> =
                (0..3).map(|n| task_line(ids[n], "running idle", 0, &list_title(&titles[n]))).collect();
            let text = Outgoing::lines(&lines);
            let shown: Vec<&str> = text.as_str().lines().collect();
            assert_eq!(shown.len(), 3, "{key}");
            for (line, id) in shown.iter().zip(ids) {
                assert!(line.starts_with(id), "{key}: {line}");
            }
            assert!(shown[0].ends_with(key), "{key}");
        }
    }

    #[test]
    fn a_title_that_is_a_secret_is_still_hidden_in_the_list() {
        let secret = format!("{}{}", concat!("gh", "p_"), "Q".repeat(36));
        let line = task_line("a1b2c3", "running idle", 0, &list_title(&secret));
        assert!(!line.as_str().contains("QQQQ") && !line.as_str().contains("ghp"), "{}", line.as_str());
        assert!(line.as_str().starts_with("a1b2c3 "));
    }

    #[test]
    fn a_token_cut_at_the_store_limit_never_shows_in_the_list() {
        let whole = format!("{} ghp_{}", "f".repeat(60), "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6");
        for keep in [66_usize, 68, 70, 72] {
            let stored: String = whole.chars().take(keep).collect();
            let shown = list_title(&stored);
            assert!(!shown.contains("ghp") && !shown.contains("aB3"), "{keep}: {shown}");
        }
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
