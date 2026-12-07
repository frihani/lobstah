//! Permission interactions: the use cases behind the `PermissionRequest` hook (SPEC 27).
//! The wait itself is in the hook process. These calls return at once and hold the task guard only for a store write.

use crate::errors::AppError;
use crate::notify::{Opened, Outcome};
use crate::tasks::Tasks;
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, TaskId};
use lobstah_core::state::Turn;

impl Tasks {
    /// A `PermissionRequest` of the task's own session. Opens an interaction through the notifier and moves the turn
    /// to PERMISSION. Returns `None` when nothing was opened (no Telegram, no topic, another session): the hook then
    /// decides nothing. A task not found is also `None`.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn permission_open(
        &self,
        task_id: Option<&TaskId>,
        runtime_id: Option<&RuntimeId>,
        session: &ClaudeSessionId,
        tool: &str,
        detail: &str,
    ) -> Result<Option<Opened>, AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let found = [
            all.iter().find(|t| task_id.is_some_and(|id| t.id == *id)),
            all.iter().find(|t| runtime_id.is_some_and(|id| t.runtime_id.as_ref() == Some(id))),
        ]
        .into_iter()
        .flatten()
        .next();
        let Some(task) = found.filter(|t| t.claude_session_id == *session) else { return Ok(None) };
        let Some(opened) = self.notifier.permission_requested(&task.id, session.as_str(), tool, detail) else {
            return Ok(None);
        };
        self.store.set_states(&task.id, task.runtime, Turn::Permission, &self.clock.now())?;
        Ok(Some(opened))
    }

    /// The outcome of an interaction, for the waiting hook.
    #[must_use]
    pub fn interaction_outcome(&self, id: i64) -> Outcome {
        self.notifier.interaction_outcome(id)
    }

    /// An answer won for the task: a PERMISSION turn goes back to WORKING. Any other turn stays.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn permission_answered(&self, task_id: &str) -> Result<(), AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let Some(task) = all.iter().find(|t| t.id.as_str() == task_id).filter(|t| t.turn == Turn::Permission) else {
            return Ok(());
        };
        self.store.set_states(&task.id, task.runtime, Turn::Working, &self.clock.now())
    }
}
