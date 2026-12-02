//! Recover: report on interrupted work, leave it paused, or resume it after a decision.

use crate::errors::AppError;
use crate::ports::{Attached, RuntimeInfo, TaskRecord};
use crate::tasks::Tasks;
use lobstah_core::recover::{plan_recover, recovery_on_leave, recovery_on_recover};
use lobstah_core::state::{AttachFacts, AttachPlan, Recovery, Refusal};

/// What the caller decided for a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoverAction {
    /// Show the evidence. Change nothing.
    Report,
    /// Resume the same Claude session.
    Recover,
    /// Keep the task paused.
    Leave,
}

/// What `recover_task` found or did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recovered {
    /// No selector was given: the tasks that need a decision.
    Summary(Vec<TaskRecord>),
    /// The task that was asked about.
    Report(Box<TaskRecord>),
    /// The task stays as it is.
    Left,
    /// The task's session. `resumed` is true when this call started it.
    Session(Attached),
}

impl Tasks {
    /// Reports on interrupted work, or acts on a decision. Only `Recover` starts anything.
    ///
    /// With an empty selector it lists the interrupted tasks. `Leave` changes the recovery value only where
    /// the state rules allow it, which is never for interrupted work. `Recover` follows the attach plan for
    /// the session, except that interrupted work does not refuse it. It takes the same lock as attach.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error, [`AppError::TaskDone`], or [`AppError::Runtime`] when tmux
    /// cannot be used. A failure changes no state.
    pub fn recover_task(&self, selector: &str, action: RecoverAction) -> Result<Recovered, AppError> {
        let _changing = self.guard()?;
        if selector.trim().is_empty() {
            let all = self.store.list()?;
            return Ok(Recovered::Summary(
                all.into_iter().filter(|t| t.recovery == Recovery::InterruptedWork).collect(),
            ));
        }
        let task = self.get_task(selector)?;
        match action {
            RecoverAction::Report => Ok(Recovered::Report(Box::new(task))),
            RecoverAction::Leave => {
                let recovery = recovery_on_leave(task.recovery);
                if recovery != task.recovery {
                    let info = RuntimeInfo {
                        runtime_id: task.runtime_id.clone(),
                        runtime: task.runtime,
                        recovery,
                        claude_started: task.claude_started,
                    };
                    self.store.set_runtime(&task.id, &info, &self.clock.now())?;
                }
                Ok(Recovered::Left)
            }
            RecoverAction::Recover => self.start_recovery(&task).map(Recovered::Session),
        }
    }

    fn start_recovery(&self, task: &TaskRecord) -> Result<Attached, AppError> {
        let facts = |session_exists: bool| AttachFacts {
            lifecycle: task.lifecycle,
            recovery: task.recovery,
            runtime: task.runtime,
            session_exists,
            claude_started: task.claude_started,
        };
        // A refusal does not depend on tmux, so tmux is asked only when the plan needs the answer.
        let plan = match plan_recover(facts(false)) {
            refused @ AttachPlan::Refuse(_) => refused,
            _ => plan_recover(facts(self.tmux.has_session(&task.tmux_session)?)),
        };
        match plan {
            AttachPlan::Refuse(Refusal::Done) => Err(AppError::TaskDone),
            AttachPlan::Refuse(Refusal::RecoveryRequired) => Err(AppError::RecoveryRequired),
            AttachPlan::Return => {
                let runtime_id = task.runtime_id.clone().ok_or(AppError::Runtime)?;
                Ok(Attached {
                    task_id: task.id.clone(),
                    tmux_session: task.tmux_session.clone(),
                    runtime_id,
                    resumed: false,
                })
            }
            AttachPlan::Resume { claude, stale_session } => {
                self.resume(task, claude, stale_session, recovery_on_recover(task.recovery))
            }
        }
    }
}
