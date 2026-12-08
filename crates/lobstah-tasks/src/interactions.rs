//! Permission interactions: the use cases behind the `PermissionRequest` hook (SPEC 27).
//! The wait itself is in the hook process. These calls return at once and hold the task guard only for a store write.

use crate::errors::AppError;
use crate::notify::{Opened, Outcome};
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, SessionName, TaskId};
use lobstah_core::state::Turn;
use lobstah_core::telegram::question::options_fit;

/// The task of a request: found by task id or runtime id, and only when `session` is its own Claude session.
fn own<'a>(
    all: &'a [TaskRecord],
    task_id: Option<&TaskId>,
    runtime_id: Option<&RuntimeId>,
    session: &ClaudeSessionId,
) -> Option<&'a TaskRecord> {
    [
        all.iter().find(|t| task_id.is_some_and(|id| t.id == *id)),
        all.iter().find(|t| runtime_id.is_some_and(|id| t.runtime_id.as_ref() == Some(id))),
    ]
    .into_iter()
    .flatten()
    .next()
    .filter(|t| t.claude_session_id == *session)
}

impl Tasks {
    /// The tmux session of the task and the presence window in seconds, when the notifier wants presence at all.
    /// `None` when the window is zero, the task or session does not match, or the read fails.
    /// It holds no guard, so the caller may run a tmux query on the answer.
    #[must_use]
    pub fn presence_target(
        &self,
        task_id: Option<&TaskId>,
        runtime_id: Option<&RuntimeId>,
        session: &ClaudeSessionId,
    ) -> Option<(SessionName, i64)> {
        let window = self.notifier.presence_window_s();
        if window <= 0 {
            return None;
        }
        let all = self.store.list().ok()?;
        own(&all, task_id, runtime_id, session).map(|t| (t.tmux_session.clone(), window))
    }

    /// A `PermissionRequest` of the task's own session. Opens an interaction through the notifier and moves the turn
    /// to PERMISSION. Returns `None` when nothing was opened (no Telegram, no topic, another session): the hook then
    /// decides nothing. A task not found is also `None`.
    ///
    /// With `at_terminal` the notifier is told that Claude draws its own prompt in the terminal. Nothing is opened
    /// to wait on, the turn does not change and the answer is `None`.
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
        at_terminal: bool,
    ) -> Result<Option<Opened>, AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let Some(task) = own(&all, task_id, runtime_id, session) else { return Ok(None) };
        if at_terminal {
            self.notifier.permission_at_terminal(&task.id, session.as_str(), tool, detail);
            return Ok(None);
        }
        let Some(opened) = self.notifier.permission_requested(&task.id, session.as_str(), tool, detail) else {
            return Ok(None);
        };
        self.store.set_states(&task.id, task.runtime, Turn::Permission, &self.clock.now())?;
        Ok(Some(opened))
    }

    /// A single choice question of the task's own session. It works like `permission_open`, with the turn QUESTION.
    /// With `at_terminal` the notifier records a note, nothing is opened and the turn does not change.
    /// Options out of bound (2 to 4, no blank label) give `None` before any write, with or without presence.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn question_open(
        &self,
        task_id: Option<&TaskId>,
        runtime_id: Option<&RuntimeId>,
        session: &ClaudeSessionId,
        question: &str,
        options: &[(String, String)],
        at_terminal: bool,
    ) -> Result<Option<Opened>, AppError> {
        if !options_fit(options) {
            return Ok(None);
        }
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let Some(task) = own(&all, task_id, runtime_id, session) else { return Ok(None) };
        if at_terminal {
            self.notifier.question_at_terminal(&task.id, session.as_str(), question);
            return Ok(None);
        }
        let Some(opened) = self.notifier.question_requested(&task.id, session.as_str(), question, options) else {
            return Ok(None);
        };
        self.store.set_states(&task.id, task.runtime, Turn::Question, &self.clock.now())?;
        Ok(Some(opened))
    }

    /// A plan approval request of the task's own session. It works like `permission_open`, with the turn PERMISSION.
    /// With `at_terminal` the notifier records a note, nothing is opened and the turn does not change.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn plan_open(
        &self,
        task_id: Option<&TaskId>,
        runtime_id: Option<&RuntimeId>,
        session: &ClaudeSessionId,
        path: &str,
        plan: &str,
        at_terminal: bool,
    ) -> Result<Option<Opened>, AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let Some(task) = own(&all, task_id, runtime_id, session) else { return Ok(None) };
        if at_terminal {
            self.notifier.plan_at_terminal(&task.id, session.as_str());
            return Ok(None);
        }
        let Some(opened) = self.notifier.plan_requested(&task.id, session.as_str(), path, plan) else {
            return Ok(None);
        };
        self.store.set_states(&task.id, task.runtime, Turn::Permission, &self.clock.now())?;
        Ok(Some(opened))
    }

    /// A question was answered for the task: a QUESTION turn goes back to WORKING. Any other turn stays.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn question_answered(&self, task_id: &str) -> Result<(), AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let Some(task) = all.iter().find(|t| t.id.as_str() == task_id).filter(|t| t.turn == Turn::Question) else {
            return Ok(());
        };
        self.store.set_states(&task.id, task.runtime, Turn::Working, &self.clock.now())
    }

    /// The task, session and creation time (ms) of a pending card.
    #[must_use]
    pub fn pending_card(&self, id: i64) -> Option<(TaskId, String, i64)> {
        self.notifier.pending_card(id)
    }

    /// Hands a pending card to the terminal. True only when this call won.
    #[must_use]
    pub fn hand_over_card(&self, id: i64, now_ms: i64) -> bool {
        self.notifier.hand_over(id, now_ms)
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
