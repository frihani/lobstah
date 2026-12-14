//! Pin or clear the star of a task. It works in any lifecycle and changes nothing else.

use crate::{AppError, TaskRecord, Tasks};

impl Tasks {
    /// Stars (`on`) or unstars the task that `selector` matches. `now` is the star time and the new `updated_at`.
    /// Starring a starred task replaces the time, as Go `SetTaskStarred` does.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error.
    pub fn set_starred(&self, selector: &str, on: bool, now: &str) -> Result<TaskRecord, AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        self.store.set_starred(&task.id, on.then_some(now), now)?;
        Ok(TaskRecord { updated_at: now.to_owned(), ..task })
    }

    /// The time the task was starred, or `None`.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn starred_at(&self, task: &TaskRecord) -> Result<Option<String>, AppError> {
        self.store.starred_at(&task.id)
    }
}
