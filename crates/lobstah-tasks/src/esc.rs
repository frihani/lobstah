//! `esc_task`: interrupts a working turn (SPEC sections 31.3 and 77).

use std::time::{Duration, Instant};

use lobstah_core::ids::TaskId;
use lobstah_core::state::{Recovery, Runtime, Turn};
use lobstah_core::task::Lifecycle;

use crate::errors::AppError;
use crate::ports::{Key, TaskRecord};
use crate::tasks::Tasks;

/// How long and how often `esc_task` waits for the turn to close.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EscWait {
    pub poll: Duration,
    pub grace: Duration,
}

/// The wait of section 77.1: a poll every 250 ms for up to 5 seconds.
pub const ESC_WAIT: EscWait = EscWait { poll: Duration::from_millis(250), grace: Duration::from_secs(5) };

/// What `esc_task` did. The task is the state after the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EscOutcome {
    /// The turn was not `WORKING`. Nothing happened.
    Idle(TaskRecord),
    /// Claude yielded. The session stays alive.
    Interrupted(TaskRecord),
    /// Claude did not yield. The session was stopped and started again.
    Restarted(TaskRecord),
}

/// True when an interrupt may go to the pane: an open task whose runtime is `STARTING` or `LIVE`.
fn may_interrupt(lifecycle: Lifecycle, runtime: Runtime) -> bool {
    lifecycle == Lifecycle::Open && matches!(runtime, Runtime::Starting | Runtime::Live)
}

impl Tasks {
    /// Presses Ctrl-C in the pane of a working task, then waits for the turn to close.
    ///
    /// The lock is held to read the task and press the key, and not during the wait: the Stop hook needs it.
    /// If the turn does not close in time, or no key was sent, one fallback holds the lock for the re-read,
    /// the second interrupt, the stop step and the attach step (SPEC 77.2 rule 3). It never sets `Recovery`.
    /// Queued input does not exist yet, so none is delivered.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error, or [`AppError::RecoveryRequired`] for a task that crashed
    /// mid-turn (SPEC is silent, so nothing changes). A failed stop or attach step of the fallback is
    /// [`AppError::Runtime`], which is `INTERNAL` (SPEC 77.2 errors line).
    pub fn esc_task(&self, selector: &str, wait: EscWait) -> Result<EscOutcome, AppError> {
        let (task, sent) = {
            let _changing = self.guard()?;
            let task = self.get_task(selector)?;
            if task.turn != Turn::Working {
                return Ok(EscOutcome::Idle(task));
            }
            if task.recovery == Recovery::InterruptedWork {
                return Err(AppError::RecoveryRequired);
            }
            let sent = self.interrupt(&task);
            (task, sent)
        };
        if sent && let Some(closed) = self.wait_for_close(&task.id, wait) {
            return Ok(EscOutcome::Interrupted(closed));
        }
        self.esc_fallback(&task)
    }

    /// Presses Ctrl-C when the task has an open, live session. True when the key was sent.
    fn interrupt(&self, task: &TaskRecord) -> bool {
        may_interrupt(task.lifecycle, task.runtime)
            && self.tmux.has_session(&task.tmux_session).unwrap_or(false)
            && self.tmux.send_key(&task.tmux_session, Key::CtrlC).is_ok()
    }

    /// The fallback of SPEC 77.1 rules 5 to 8, all under one lock.
    ///
    /// It reads the task again and ends nothing when the world changed during the wait. The second interrupt
    /// is not followed by a wait, because the 5 second window is spent (rule 8).
    fn esc_fallback(&self, first: &TaskRecord) -> Result<EscOutcome, AppError> {
        let _changing = self.guard()?;
        let now = self.get_task(first.id.as_str())?;
        let unchanged = now.lifecycle == Lifecycle::Open
            && now.runtime_id == first.runtime_id
            && now.tmux_session == first.tmux_session
            && now.recovery == Recovery::None;
        // A closed turn, or a task that moved on, gets the plain state and no flag.
        if now.turn != Turn::Working || !unchanged {
            return Ok(EscOutcome::Interrupted(now));
        }
        self.interrupt(&now);
        self.stop_locked(now.clone()).map_err(|_| AppError::Runtime)?;
        self.attach_locked(now.id.as_str(), false).map_err(|_| AppError::Runtime)?;
        Ok(EscOutcome::Restarted(self.get_task(now.id.as_str())?))
    }

    /// Polls without the lock. Returns the task once its turn is not `WORKING`, and `None` on a timeout or a read failure.
    fn wait_for_close(&self, id: &TaskId, wait: EscWait) -> Option<TaskRecord> {
        let start = Instant::now(); // no-mut: the start is fixed
        while start.elapsed() < wait.grace {
            std::thread::sleep(wait.poll);
            let current = self.get_task(id.as_str()).ok()?;
            if current.turn != Turn::Working {
                return Some(current);
            }
        }
        None
    }
}
