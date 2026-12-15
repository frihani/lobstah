//! The fixed reply lines of the slash commands that name nothing channel-specific, and the list shaping.
//!
//! One command gets at most one fixed reply. No line holds an argument, a title or a command line.

use lobstah_core::channel::Outgoing;
use lobstah_tasks::{AppError, EscOutcome};

pub const NO_SHELL: &str = "There is no free-text shell. Use /run and tap a button.";
pub const NEW_USAGE: &str = "Usage: /new followed by the first prompt.";
pub const RENAME_USAGE: &str = "Usage: /rename followed by the new title.";
pub const RENAMED: &str = "Task renamed.";
pub const RENAME_REFUSED: &str = "That title is not accepted. Nothing changed.";
pub const STARRED: &str = "Starred. The icon stays on \u{2B50}\u{FE0F} until you /unstar.";
pub const UNSTARRED: &str = "Unstarred.";
pub const STAR_FAILED: &str = "Could not star. Nothing changed.";
pub const UNSTAR_FAILED: &str = "Could not unstar. Nothing changed.";
pub const DONE: &str = "Task marked done.";
pub const DONE_HINT: &str = "History is kept. Send /reopen to continue.";
pub const STATUS_RESTART: &str = "Claude is not running. Send a message or /restart to start it.";
pub const STATUS_REOPEN: &str = "Send /reopen to open it again.";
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
pub const RECOVER: &str = "Work in this task was interrupted. Run lobstah recover in a terminal. Nothing was sent.";

/// Every neutral fixed line, for the tests.
#[cfg(test)]
pub(crate) const ALL: [&str; 28] = [
    NO_SHELL,
    NEW_USAGE,
    RENAME_USAGE,
    RENAMED,
    RENAME_REFUSED,
    STARRED,
    UNSTARRED,
    STAR_FAILED,
    UNSTAR_FAILED,
    DONE,
    DONE_HINT,
    STATUS_RESTART,
    STATUS_REOPEN,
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
    RECOVER,
];

/// Most tasks one `/tasks` reply lists.
pub(crate) const LIST_MAX: usize = 20;
/// Most characters of one title in the list.
pub(crate) const LIST_TITLE: usize = 40;

pub(crate) fn task_line(short_id: &str, state: &str, queued: usize, title: &str) -> Outgoing {
    Outgoing::new(&format!("{short_id} {state} queued {queued} {title}"))
}

/// The title as the list shows it: redacted first, then cut on a character boundary.
#[must_use]
pub fn list_title(raw: &str) -> String {
    Outgoing::new(raw).as_str().chars().take(LIST_TITLE).collect()
}

/// The fixed line for a refused `done` or `archive`.
#[must_use]
pub const fn lifecycle_error(e: &AppError) -> &'static str {
    match e {
        AppError::Working => WORKING,
        AppError::InvalidTransition => IS_ARCHIVED,
        _ => FAILED,
    }
}

pub(crate) const fn esc_line(outcome: &Result<EscOutcome, AppError>) -> &'static str {
    match outcome {
        Ok(EscOutcome::Idle(_)) => ESC_IDLE,
        Ok(EscOutcome::Interrupted(_) | EscOutcome::Restarted(_)) => INTERRUPTED,
        Err(AppError::RecoveryRequired) => RECOVER,
        Err(AppError::InvalidInput(_)) => ESC_FAILED,
        Err(_) => FAILED,
    }
}
