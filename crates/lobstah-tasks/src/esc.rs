//! `esc_task`: interrupts a working turn (SPEC sections 31.3 and 77, as changed by DECISIONS item 24).

use lobstah_core::state::{Recovery, Runtime, Turn, end_turn};
use lobstah_core::task::Lifecycle;

use crate::errors::AppError;
use crate::ports::{Key, TaskRecord};
use crate::tasks::Tasks;

/// What `esc_task` did. The task is the state after the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EscOutcome {
    /// Nothing to do. Nothing happened.
    Idle(TaskRecord),
    /// Ctrl-C reached the pane and the turn is now `WAITING`. The session stays alive.
    Interrupted(TaskRecord),
    /// The session was stopped and started again with `--restart`.
    Restarted(TaskRecord),
}

/// The error text of a working turn whose pane cannot be reached.
const UNREACHABLE: &str =
    "the session is not reachable. Run `lobstah esc --restart` to restart it, or `lobstah attach` to open it";

/// True when an interrupt may go to the pane: an open task whose runtime is `STARTING` or `LIVE`.
fn may_interrupt(lifecycle: Lifecycle, runtime: Runtime) -> bool {
    lifecycle == Lifecycle::Open && matches!(runtime, Runtime::Starting | Runtime::Live)
}

impl Tasks {
    /// Presses Ctrl-C in the pane of a working task and ends its turn at once. Claude Code runs no hook
    /// for an interrupt, so the daemon sets the turn itself. `restart` is the hard path for a hung session.
    ///
    /// Everything runs under one lock. Without `restart`: a turn that is not `WORKING` is a no-op, and when the
    /// key was sent the turn becomes `WAITING` by the rule of a stop. With `restart`: Ctrl-C if a session is
    /// live, then the stop step and the attach step. It never sets `Recovery`.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error, or [`AppError::RecoveryRequired`] for a task that crashed
    /// mid-turn. Without `restart`, a working turn whose key was not sent is [`AppError::InvalidInput`] and
    /// changes nothing. A failed stop or attach step is [`AppError::Runtime`].
    pub fn esc_task(&self, selector: &str, restart: bool) -> Result<EscOutcome, AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        if restart {
            return self.esc_restart(task);
        }
        if task.turn != Turn::Working {
            return Ok(EscOutcome::Idle(task));
        }
        if task.recovery == Recovery::InterruptedWork {
            return Err(AppError::RecoveryRequired);
        }
        if !self.interrupt(&task) {
            return Err(AppError::InvalidInput(UNREACHABLE));
        }
        let (turn, now) = (end_turn(task.turn), self.clock.now());
        self.store.set_states(&task.id, task.runtime, turn, &now)?;
        self.cancel_delivery(&task.id);
        self.close_turn_record(&task, None, &now);
        Ok(EscOutcome::Interrupted(TaskRecord { turn, updated_at: now, ..task }))
    }

    /// Presses Ctrl-C when the task has an open, live session. True when the key was sent.
    fn interrupt(&self, task: &TaskRecord) -> bool {
        may_interrupt(task.lifecycle, task.runtime)
            && self.tmux.has_session(&task.tmux_session).unwrap_or(false)
            && self.tmux.send_key(&task.tmux_session, Key::CtrlC).is_ok()
    }

    /// The hard path. The flag is the user's word that the session hangs, so any turn of an open task with a
    /// runtime counts, and so does a working turn with none. The caller holds the lock.
    fn esc_restart(&self, task: TaskRecord) -> Result<EscOutcome, AppError> {
        if task.recovery == Recovery::InterruptedWork {
            return Err(AppError::RecoveryRequired);
        }
        let running = matches!(task.runtime, Runtime::Starting | Runtime::Live);
        if task.lifecycle != Lifecycle::Open || !(running || task.turn == Turn::Working) {
            return Ok(EscOutcome::Idle(task));
        }
        self.interrupt(&task);
        self.stop_locked(task.clone()).map_err(|_| AppError::Runtime)?;
        self.attach_locked(task.id.as_str(), false).map_err(|_| AppError::Runtime)?;
        Ok(EscOutcome::Restarted(self.get_task(task.id.as_str())?))
    }
}
