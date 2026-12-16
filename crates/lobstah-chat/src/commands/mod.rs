//! The slash commands: which one works where, which use case it calls and which fixed line answers.
//!
//! The place rule, the argument rule and the reply per outcome are neutral. The use cases are `Cases`, which the tool
//! implements, in the style of `Desk`. The place lookups and the replies are `Flows`. The words that name a channel
//! (the names of its places, the help text) come in as `Words`. No log line holds an argument, a title or text.
//! `/delete`, `/purge` and a free-text `/run` have no arm here and never run.

#[cfg(test)]
mod fake;
mod restart;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod tests;
mod texts;
#[cfg(test)]
mod texts_tests;

use lobstah_core::channel::surface::SurfaceRef;
use lobstah_core::channel::{Name, Outgoing};
use lobstah_core::state::{Recovery, Runtime};
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, EscOutcome, TaskRecord};

use crate::inbound::{Flows, LookupFailed};
pub use restart::{ARCHIVED_LINE, DONE_LINE, FAILED_LINE, RESTARTING, RUNNING};
use restart::{Restart, restart_reply};
pub use texts::{
    ALREADY_ARCHIVED, ALREADY_DONE, ALREADY_OPEN, ARCHIVED_NOW, DONE, DONE_HINT, ESC_FAILED, ESC_IDLE, FAILED,
    INTERRUPTED, IS_ARCHIVED, NEW_USAGE, NO_OPEN_TASKS, NO_SHELL, NOT_RUNNING_STOP, RECOVER, RENAME_REFUSED,
    RENAME_USAGE, RENAMED, REOPENED, STAR_FAILED, STARRED, STATUS_REOPEN, STATUS_RESTART, STOPPED, UNSTAR_FAILED,
    UNSTARRED, WORKING, lifecycle_error, list_title,
};
use texts::{LIST_MAX, esc_line, task_line};

/// The words one channel gives to the commands, each with one source in the channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Words {
    /// The refusal for a task-place command in the top level or in a place with no task.
    pub task_only: &'static str,
    /// The refusal for a top-level command in a place that has a task.
    pub top_only: &'static str,
    /// The help text.
    pub help: &'static str,
    /// The reply when a place has no task.
    pub no_task: &'static str,
    /// The log line when the task lookup of a place fails.
    pub lookup_failed: &'static str,
}

/// The use cases the commands call. Each method is one use case, or one card or reply call. The tool implements it.
pub trait Cases {
    /// The open tasks, oldest first as the store lists them.
    ///
    /// # Errors
    /// Fails as the use case fails.
    fn list_open(&self) -> Result<Vec<TaskRecord>, AppError>;
    /// The count of inputs queued for the task. A failed count is 0.
    fn queued(&self, task: &TaskRecord) -> usize;
    /// The task a selector names.
    ///
    /// # Errors
    /// Fails as the lookup fails.
    fn get(&self, selector: &str) -> Result<TaskRecord, AppError>;
    /// Marks the task done without force. `Ok(true)` when it changed.
    ///
    /// # Errors
    /// Fails as the use case fails. A task with work in flight is refused.
    fn complete(&self, task: &str) -> Result<bool, AppError>;
    /// Archives the task without force. `Ok(true)` when it changed.
    ///
    /// # Errors
    /// Fails as the use case fails. A task with work in flight is refused.
    fn archive(&self, task: &str) -> Result<bool, AppError>;
    /// Reopens the task. `Ok(true)` when it changed.
    ///
    /// # Errors
    /// Fails as the use case fails.
    fn reopen_task(&self, task: &str) -> Result<bool, AppError>;
    /// Stops the runtime of the task and keeps it open. `Ok(true)` when a runtime was stopped.
    ///
    /// # Errors
    /// Fails as the use case fails.
    fn stop(&self, task: &str) -> Result<bool, AppError>;
    /// Sends Esc to the task, with no restart.
    ///
    /// # Errors
    /// Fails as the use case fails.
    fn esc(&self, task: &str) -> Result<EscOutcome, AppError>;
    /// Renames the task.
    ///
    /// # Errors
    /// Fails as the use case fails. `InvalidInput` is a title the use case refuses.
    fn rename(&self, task: &str, title: &str) -> Result<(), AppError>;
    /// Pins (`on`) or clears the star of the task. It works in any lifecycle and changes nothing else.
    ///
    /// # Errors
    /// Fails as the use case fails.
    fn set_starred(&self, task: &str, on: bool) -> Result<(), AppError>;
    /// Starts the session of the task if none runs. `Ok(true)` when this call started one.
    ///
    /// # Errors
    /// Fails as the use case fails. It never stops a runtime.
    fn restart_task(&self, task: &str) -> Result<bool, AppError>;
    /// Offers the run menu card of the task in `at`.
    fn offer_run(&self, at: &SurfaceRef, task: &str);
    /// Offers the recover card of the task in `at`.
    fn offer_recover(&self, at: &SurfaceRef, task: &str);
    /// Replies in `at` with the list of tasks that need recovery.
    fn list_recover(&self, at: &SurfaceRef);
    /// Queues text that has passed redaction as a reply in `at`.
    fn reply_out(&self, at: &SurfaceRef, text: &Outgoing);
}

/// The one hint a status line adds: restart for an open task with no runtime, reopen for a finished one.
fn status_hint(t: &TaskRecord) -> Option<&'static str> {
    if t.lifecycle != Lifecycle::Open {
        return Some(STATUS_REOPEN);
    }
    let stopped = matches!(t.runtime, Runtime::None | Runtime::Paused | Runtime::Interrupted);
    (stopped && t.recovery == Recovery::None).then_some(STATUS_RESTART)
}

/// One command run for one place.
pub struct Dispatch<'a> {
    /// The channel name. It starts each log line.
    pub label: &'a str,
    /// The channel words.
    pub words: &'a Words,
    /// The place lookups and the replies.
    pub flows: &'a dyn Flows,
    /// The use cases.
    pub cases: &'a dyn Cases,
    /// One id-only line at a time. Never message text.
    pub log: &'a dyn Fn(&str),
}

impl Dispatch<'_> {
    /// Runs the known command `name` in `at`. A command runs only in the place kind that owns it.
    pub fn run(&self, at: &SurfaceRef, name: Name, args: &str) {
        let top = self.flows.top_level(at);
        let unlinked = if top {
            false
        } else {
            match self.flows.task_at(at) {
                Ok(found) => found.is_none(),
                Err(LookupFailed) => return self.lookup_failed(),
            }
        };
        if name == Name::Recover {
            return if top || unlinked { self.cases.list_recover(at) } else { self.recover_card(at) };
        }
        match (top || unlinked, name.topic_only()) {
            (false, false) => return self.flows.reply(at, self.words.top_only),
            (true, true) => return self.flows.reply(at, self.words.task_only),
            _ => {}
        }
        match name {
            Name::Tasks => self.list_open(at),
            Name::New if args.is_empty() => self.flows.reply(at, NEW_USAGE),
            Name::New => self.flows.start_task(args, unlinked.then_some(at)),
            Name::Help => self.flows.reply(at, self.words.help),
            Name::Run if !args.is_empty() => self.flows.reply(at, NO_SHELL),
            _ => self.in_task(at, name, args),
        }
    }

    fn lookup_failed(&self) {
        (self.log)(&format!("{}: {}", self.label, self.words.lookup_failed));
    }

    /// `/recover` in a task place: the card of that task, found by its own lookup.
    fn recover_card(&self, at: &SurfaceRef) {
        match self.flows.task_at(at) {
            Ok(Some(id)) => self.cases.offer_recover(at, &id),
            Ok(None) => self.flows.reply(at, self.words.no_task),
            Err(LookupFailed) => self.lookup_failed(),
        }
    }

    fn in_task(&self, at: &SurfaceRef, name: Name, args: &str) {
        let id = match self.flows.task_at(at) {
            Ok(Some(id)) => id,
            Ok(None) => return self.flows.reply(at, self.words.no_task),
            Err(LookupFailed) => return self.lookup_failed(),
        };
        let cases = self.cases;
        let line = match name {
            Name::Run => return cases.offer_run(at, &id),
            Name::Restart => return self.restart(at, &id),
            Name::Status => self.status_line(&id),
            Name::Done => match cases.complete(&id) {
                // The use case tells the topic "Task marked done.", so only the hint is replied here.
                Ok(true) => DONE_HINT.to_owned(),
                Ok(false) => ALREADY_DONE.to_owned(),
                Err(e) => lifecycle_error(&e).to_owned(),
            },
            Name::Archive => match cases.archive(&id) {
                Ok(changed) => if changed { ARCHIVED_NOW } else { ALREADY_ARCHIVED }.to_owned(),
                Err(e) => lifecycle_error(&e).to_owned(),
            },
            Name::Reopen => match cases.reopen_task(&id) {
                Ok(changed) => if changed { REOPENED } else { ALREADY_OPEN }.to_owned(),
                Err(_) => FAILED.to_owned(),
            },
            Name::Stop => match cases.stop(&id) {
                Ok(true) => STOPPED.to_owned(),
                Ok(false) => NOT_RUNNING_STOP.to_owned(),
                Err(_) => FAILED.to_owned(),
            },
            Name::Esc => esc_line(&cases.esc(&id)).to_owned(),
            Name::Rename if args.is_empty() => RENAME_USAGE.to_owned(),
            Name::Rename => match cases.rename(&id, args) {
                Ok(()) => RENAMED.to_owned(),
                Err(AppError::InvalidInput(_)) => RENAME_REFUSED.to_owned(),
                Err(_) => FAILED.to_owned(),
            },
            Name::Star => if cases.set_starred(&id, true).is_ok() { STARRED } else { STAR_FAILED }.to_owned(),
            Name::Unstar => if cases.set_starred(&id, false).is_ok() { UNSTARRED } else { UNSTAR_FAILED }.to_owned(),
            _ => return,
        };
        self.flows.reply(at, &line);
    }

    fn status_line(&self, id: &str) -> String {
        let Ok(t) = self.cases.get(id) else { return FAILED.to_owned() };
        let queued = self.cases.queued(&t);
        let line = format!(
            "State {}. Turn {}. Runtime {}. Queued {queued}.",
            t.lifecycle.as_str(),
            t.turn.as_str(),
            t.runtime.as_str()
        );
        match status_hint(&t) {
            Some(hint) => format!("{line} {hint}"),
            None => line,
        }
    }

    fn restart(&self, at: &SurfaceRef, id: &str) {
        match restart_reply(&self.cases.restart_task(id)) {
            Restart::Say(line) => self.flows.reply(at, line),
            Restart::RecoverCard => self.cases.offer_recover(at, id),
            Restart::Finished => match self.cases.get(id).map(|t| t.lifecycle) {
                Ok(Lifecycle::Archived) => self.flows.reply(at, ARCHIVED_LINE),
                Ok(_) => self.flows.reply(at, DONE_LINE),
                Err(_) => self.flows.reply(at, FAILED_LINE),
            },
        }
    }

    /// The open tasks: short id, state, queued count and the title. The reply redacts the title.
    fn list_open(&self, at: &SurfaceRef) {
        let Ok(open) = self.cases.list_open() else { return self.flows.reply(at, FAILED) };
        if open.is_empty() {
            return self.flows.reply(at, NO_OPEN_TASKS);
        }
        let mut lines: Vec<Outgoing> = open.iter().take(LIST_MAX).map(|t| self.list_line(t)).collect(); // no-mut: the overflow line is pushed below
        if open.len() > LIST_MAX {
            lines.push(Outgoing::new(&format!("and {} more", open.len().saturating_sub(LIST_MAX))));
        }
        self.cases.reply_out(at, &Outgoing::lines(&lines));
    }

    /// One line, redacted on its own. The line holds an id first, so a key at the end of a title has no value to take.
    fn list_line(&self, t: &TaskRecord) -> Outgoing {
        let queued = self.cases.queued(t);
        let title = list_title(&t.title);
        task_line(&t.short_id.to_string(), &format!("{} {}", t.runtime.as_str(), t.turn.as_str()), queued, &title)
    }
}
