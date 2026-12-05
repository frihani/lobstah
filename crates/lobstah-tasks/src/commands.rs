//! The run offer: the `! command` lines in a task's recent replies.

use std::collections::HashSet;

use crate::errors::AppError;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::bang::bang_commands;

/// Replies kept per task.
pub const REPLIES_KEPT: usize = 10;

/// Commands offered when the caller gives no limit.
pub const DEFAULT_OFFER: usize = 3;

/// Most commands one call returns.
pub const MAX_OFFER: usize = 10;

impl Tasks {
    /// The task, resolved once, and the commands of its stored replies: newest reply first, the order of a reply kept,
    /// an exact repeat dropped (the newest stays). At most `limit` commands, [`DEFAULT_OFFER`] when `None`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] when `limit` is 0 or over [`MAX_OFFER`] (checked first), with the selector errors
    /// of `get_task`, or with the store error.
    pub fn task_commands(&self, selector: &str, limit: Option<usize>) -> Result<(TaskRecord, Vec<String>), AppError> {
        let limit = limit.unwrap_or(DEFAULT_OFFER);
        if limit == 0 || limit > MAX_OFFER {
            return Err(AppError::InvalidInput("the limit must be from 1 to 10"));
        }
        let task = self.get_task(selector)?;
        let mut seen = HashSet::new(); // no-mut: remembers the commands already offered
        let offered = self
            .store
            .replies(&task.id)?
            .iter()
            .flat_map(|reply| bang_commands(reply))
            .filter(|command| seen.insert(command.clone()))
            .take(limit)
            .collect();
        Ok((task, offered))
    }
}
