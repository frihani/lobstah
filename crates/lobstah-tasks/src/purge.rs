//! `purge`, first half: delete empty initiated tasks (SPEC section 31.2). Nothing here touches the disk.

use crate::errors::AppError;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::ids::TaskId;
use lobstah_core::state::Turn;
use lobstah_core::task::Lifecycle;

/// Whether any sign of a first prompt is stored for the task: a prompt text or a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompted {
    No,
    Yes,
}

/// The rule: turn `NEW`, lifecycle `DONE` or `ARCHIVED`, no stored prompt or reply, not started from Telegram.
///
/// An `OPEN` task is never eligible, whatever else is true.
pub fn eligible(task: &TaskRecord, prompted: Prompted) -> bool {
    matches!(task.lifecycle, Lifecycle::Done | Lifecycle::Archived)
        && task.turn == Turn::New
        && prompted == Prompted::No
        && !task.origin.eq_ignore_ascii_case("telegram")
}

/// The outcome of a confirmed purge, one entry per id the caller sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Purged {
    pub deleted: Vec<TaskRecord>,
    /// Ids that are unknown, not a full id, no longer eligible or repeated. Nothing was changed for them.
    pub skipped: Vec<String>,
    /// Tasks that were eligible and could not be removed. They are kept.
    pub failed: Vec<TaskRecord>,
}

impl Tasks {
    /// True only when the store says the task has no recorded folder path and was not imported.
    ///
    /// A read error answers false: a task that cannot be checked is never eligible.
    fn never_kept_or_imported(&self, id: &TaskId) -> bool {
        let Ok(paths) = self.store.task_paths() else { return false };
        if paths.iter().any(|(p, _)| p == id) {
            return false;
        }
        matches!(self.store.is_imported(id), Ok(false))
    }

    fn is_empty_initiated(&self, task: &TaskRecord) -> Result<bool, AppError> {
        if !eligible(task, Prompted::No) {
            return Ok(false);
        }
        if !self.never_kept_or_imported(&task.id) {
            return Ok(false);
        }
        // A starred task is pinned by a person: never purged. A read error counts as starred.
        if !matches!(self.store.starred_at(&task.id), Ok(None)) {
            return Ok(false);
        }
        let sign = !self.store.first_prompt(&task.id)?.is_empty()
            || !self.store.replies(&task.id)?.is_empty()
            || !self.store.turns(&task.id)?.is_empty();
        Ok(eligible(task, if sign { Prompted::Yes } else { Prompted::No }))
    }

    /// The tasks a purge would delete now. It changes nothing and makes no terminal call.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn purge_candidates(&self) -> Result<Vec<TaskRecord>, AppError> {
        let _changing = self.guard()?;
        let mut found = Vec::new(); // no-mut: one entry per eligible task
        for task in self.store.list()? {
            if self.is_empty_initiated(&task)? {
                found.push(task);
            }
        }
        Ok(found)
    }

    /// Deletes each task named by its exact full id, only if it is eligible at this moment, under one lock.
    ///
    /// Each delete uses the steps of `delete_task`. One failure never stops the rest. An empty list deletes nothing.
    ///
    /// # Errors
    ///
    /// Fails with the store error when the tasks cannot be read.
    pub fn purge_tasks(&self, ids: &[String]) -> Result<Purged, AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let mut out = Purged::default(); // no-mut: filled per id
        for id in ids {
            let found = all.iter().find(|t| t.id.as_str() == id);
            let Some(task) = found.filter(|t| !out.deleted.iter().any(|d| d.id == t.id)) else {
                out.skipped.push(id.clone());
                continue;
            };
            match self.is_empty_initiated(task) {
                Ok(true) => match self.remove_locked(task) {
                    Ok(()) => out.deleted.push(task.clone()),
                    Err(_) => out.failed.push(task.clone()),
                },
                Ok(false) => out.skipped.push(id.clone()),
                Err(_) => out.failed.push(task.clone()),
            }
        }
        Ok(out)
    }
}
