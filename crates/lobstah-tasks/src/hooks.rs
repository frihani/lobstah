//! Runtime reports and Claude hook events.

use crate::errors::AppError;
use crate::ports::{HookEvent, RuntimeInfo};
use crate::tasks::Tasks;
use lobstah_core::ids::{RuntimeId, TaskId};
use lobstah_core::recover::recovery_after_hook;
use lobstah_core::state::{ExitEffect, ExitStatus, HookKind, Runtime, States, apply_hook, on_exit};
use lobstah_core::task::Lifecycle;

impl Tasks {
    /// Records that Claude started under the task's session id. A later resume then uses `--resume`.
    ///
    /// A report from a runtime id that is not the task's current one is refused, so a replaced session cannot set it.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when no task has this id and runtime id, or with the store error.
    pub fn runtime_started(&self, task_id: &TaskId, runtime_id: &RuntimeId) -> Result<(), AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let task = all
            .iter()
            .find(|t| t.id == *task_id && t.runtime_id.as_ref() == Some(runtime_id))
            .ok_or(AppError::NotFound)?;
        if task.claude_started {
            return Ok(());
        }
        let info = RuntimeInfo {
            runtime_id: task.runtime_id.clone(),
            runtime: task.runtime,
            recovery: task.recovery,
            claude_started: true,
        };
        self.store.set_runtime(&task.id, &info, &self.clock.now())
    }

    /// Applies the wrapper's report that Claude ended.
    ///
    /// It acts only when the runtime id is the task's current one and the runtime was still expected to be
    /// alive. A report that follows a stop, done, archive or exit therefore changes nothing. A clean exit
    /// marks an open task done. Any other exit leaves it open. Both set the runtime to `NONE`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when no task has this id and runtime id, or with the store error.
    pub fn runtime_exited(&self, task_id: &TaskId, runtime_id: &RuntimeId, status: ExitStatus) -> Result<(), AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let task = all
            .iter()
            .find(|t| t.id == *task_id && t.runtime_id.as_ref() == Some(runtime_id))
            .ok_or(AppError::NotFound)?;
        match on_exit(States { runtime: task.runtime, turn: task.turn }, status) {
            ExitEffect::Nothing => Ok(()),
            ExitEffect::Ended { done: true, turn } if task.lifecycle == Lifecycle::Open => {
                self.store.set_ended(&task.id, Lifecycle::Done, Runtime::None, turn, &self.clock.now())
            }
            ExitEffect::Ended { turn, .. } => self.store.set_states(&task.id, Runtime::None, turn, &self.clock.now()),
        }
    }

    /// Applies one Claude hook event to the task it belongs to.
    ///
    /// The task is found by id, then by runtime id, then by the Claude session id of the event.
    /// An event that changes nothing is a success.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when no task matches, or with the store error.
    pub fn hook_event(
        &self,
        task_id: Option<&TaskId>,
        runtime_id: Option<&RuntimeId>,
        event: &HookEvent,
    ) -> Result<(), AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let session = event.session_id.as_ref();
        let task = [
            all.iter().find(|t| task_id.is_some_and(|id| t.id == *id)),
            all.iter().find(|t| runtime_id.is_some_and(|id| t.runtime_id.as_ref() == Some(id))),
            all.iter().find(|t| session.is_some_and(|s| t.claude_session_id == *s)),
        ]
        .into_iter()
        .flatten()
        .next()
        .ok_or(AppError::NotFound)?;
        let matches = session.is_some_and(|s| task.claude_session_id == *s);
        let now_states = States { runtime: task.runtime, turn: task.turn };
        match apply_hook(HookKind::from_name(&event.name), now_states, matches) {
            Some(next) => {
                let now = self.clock.now();
                self.store.set_states(&task.id, next.runtime, next.turn, &now)?;
                // Claude reporting again ends RECOVERING.
                let recovery = recovery_after_hook(task.recovery, next.runtime);
                if recovery == task.recovery {
                    return Ok(());
                }
                let info = RuntimeInfo {
                    runtime_id: task.runtime_id.clone(),
                    runtime: next.runtime,
                    recovery,
                    claude_started: task.claude_started,
                };
                self.store.set_runtime(&task.id, &info, &now)
            }
            None => Ok(()),
        }
    }
}
