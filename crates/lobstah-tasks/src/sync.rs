//! Sync: bring recorded runtime state in line with the live tmux sessions (SPEC section 78).
//!
//! Built: tier 2 (rules 3 to 7, 15, 19) and tier 4 rule 11. Not built: tier 3 (no stored interactions or
//! tool operations), tier 1 (no Telegram) and tier 4 rule 12 (no last activity time is stored).

use crate::errors::AppError;
use crate::ports::{LiveSession, RuntimeInfo, TaskRecord};
use crate::tasks::Tasks;
use lobstah_core::state::{Recovery, Runtime, Turn, classify_lost};
use lobstah_core::task::Lifecycle;

/// What one pass found.
#[derive(Debug, Default)]
pub struct SyncReport {
    /// Tasks whose session vanished. In a dry run they are as read before any change, else as read after it.
    pub interrupted: Vec<TaskRecord>,
    /// Report-only warnings.
    pub contradictions: Vec<String>,
    /// Short ids of tasks whose runtime write failed. They are skipped and not in `interrupted` (rule 15).
    pub runtime_failed: Vec<String>,
    /// Short ids of tasks whose turn write failed. The runtime is written and the task is reported (rule 19).
    pub turn_failed: Vec<String>,
}

/// The change tier 2 makes to one task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fix {
    pub runtime: Runtime,
    pub recovery: Recovery,
    /// The turn is cut off and becomes ERROR (rule 7).
    pub stuck: bool,
}

/// Rule 5: the session name matches, and the runtime id matches or the session has none.
///
/// A task row with no runtime id matches by name alone, so an old row is never called dead by mistake.
pub(crate) fn has_live_session(task: &TaskRecord, sessions: &[LiveSession]) -> bool {
    sessions.iter().any(|s| {
        s.name == task.tmux_session.as_str()
            && match (&s.runtime_id, &task.runtime_id) {
                (Some(live), Some(recorded)) => live == recorded.as_str(),
                _ => true,
            }
    })
}

/// Rules 3, 4, 6 and 7: the change for one task, or none.
pub(crate) fn tier2(task: &TaskRecord, sessions: &[LiveSession]) -> Option<Fix> {
    let applies = task.lifecycle == Lifecycle::Open
        && matches!(task.runtime, Runtime::Starting | Runtime::Live)
        && !has_live_session(task, sessions);
    if !applies {
        return None;
    }
    let (runtime, recovery) = classify_lost(task.turn);
    let cut_off = matches!(task.turn, Turn::Working | Turn::Question | Turn::Permission);
    let stuck = cut_off && recovery == Recovery::InterruptedWork;
    (runtime != task.runtime || recovery != task.recovery || stuck).then_some(Fix { runtime, recovery, stuck })
}

/// Rule 11: a done or archived task with a session. The task id tag decides. An untagged session counts by its name.
pub(crate) fn contradiction(task: &TaskRecord, sessions: &[LiveSession]) -> Option<String> {
    if !matches!(task.lifecycle, Lifecycle::Done | Lifecycle::Archived) {
        return None;
    }
    let live = sessions.iter().any(|s| match &s.task_id {
        Some(tag) => tag == task.id.as_str(),
        None => s.name == task.tmux_session.as_str(),
    });
    live.then(|| {
        let short = task.short_id.as_str();
        format!(
            "task {short} {:?} is {} but its tmux session is still alive -- run `lobstah reopen {short}` if this should still be open",
            task.title,
            task.lifecycle.as_str()
        )
    })
}

impl Tasks {
    /// One sync pass. It holds the one state lock for the whole pass and runs `list-sessions` once.
    ///
    /// It never starts or kills a session. In a dry run it changes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the tasks cannot be read, and with [`AppError::Runtime`] when
    /// the session list fails.
    pub fn sync(&self, dry_run: bool) -> Result<SyncReport, AppError> {
        let _changing = self.guard()?;
        let tasks = self.store.list()?;
        let sessions = self.tmux.list_sessions()?;
        let mut found: Vec<&TaskRecord> = Vec::new(); // no-mut: filled as each task is handled
        let mut runtime_failed = Vec::new(); // no-mut: filled as each task is handled
        let mut turn_failed = Vec::new(); // no-mut: filled as each task is handled
        for task in &tasks {
            let Some(fix) = tier2(task, &sessions) else { continue };
            if dry_run {
                found.push(task);
                continue;
            }
            match self.apply_fix(task, fix) {
                Ok(turn_written) => {
                    found.push(task);
                    if !turn_written {
                        turn_failed.push(task.short_id.as_str().to_owned());
                    }
                }
                Err(_) => runtime_failed.push(task.short_id.as_str().to_owned()),
            }
        }
        let interrupted = if dry_run {
            found.into_iter().cloned().collect()
        } else {
            let fresh = self.store.list().unwrap_or_default();
            found.iter().filter_map(|t| fresh.iter().find(|f| f.id == t.id).cloned()).collect()
        };
        let contradictions = tasks.iter().filter_map(|t| contradiction(t, &sessions)).collect();
        Ok(SyncReport { interrupted, contradictions, runtime_failed, turn_failed })
    }

    /// Writes the runtime and recovery states, then ERROR for a stuck turn.
    ///
    /// Returns whether the turn write went through (true when none was needed). A failed turn write is not an error (rule 19).
    fn apply_fix(&self, task: &TaskRecord, fix: Fix) -> Result<bool, AppError> {
        let now = self.clock.now();
        let info = RuntimeInfo {
            runtime_id: task.runtime_id.clone(),
            runtime: fix.runtime,
            recovery: fix.recovery,
            claude_started: task.claude_started,
        };
        self.store.set_runtime(&task.id, &info, &now)?;
        self.close_turn_record(task, None, &now);
        let turn_written = !fix.stuck || self.store.set_states(&task.id, fix.runtime, Turn::Error, &now).is_ok();
        Ok(turn_written)
    }
}
