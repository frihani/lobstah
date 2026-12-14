//! Idle-session stop (SPEC 68.9 rules 3 to 7) and the stored activity time. Only `reminder.stop_idle` stops here.
//!
//! The activity time is the last own-session hook event handled by `hook_event` (not `MessageDisplay`) or the last successful injection of `task.send`.
//! The spec names the field but not the rule, so this is the smallest one. An empty or unreadable time is never a candidate.
//! Lock order: the one `changing` lock, taken per task, then the store's own lock. The tmux client query runs under the lock.
//! A task is stopped only after a second read under the lock. No title or prompt text reaches a log.

use crate::errors::AppError;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::ids::{SessionName, TaskId};
use lobstah_core::search;
use lobstah_core::state::{Recovery, Runtime, Turn};
use lobstah_core::task::Lifecycle;
use std::sync::Mutex;

/// At most 200 candidates per `stop_idle` call.
pub const IDLE_BATCH_MAX: usize = 200;

/// Seconds without activity before a flagged session counts as idle. The daemon may shorten it for tests.
pub const IDLE_DEFAULT_SECS: u64 = 600;

/// The port for the last activity time of a task.
pub trait ActivityStore: Send + Sync {
    /// Writes the last activity time (RFC 3339 UTC) of the task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn touch_activity(&self, id: &TaskId, at: &str) -> Result<(), AppError>;

    /// Reads the last activity time. Empty text means none was recorded. A missing task reads empty.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn last_activity(&self, id: &TaskId) -> Result<String, AppError>;
}

/// The store ports a task store adds to the task rows. It exists so `TaskStore` names one supertrait.
pub trait StoreParts:
    crate::reminders::ReminderStore + crate::inputs::InputStore + ActivityStore + crate::bets::BetStore
{
}

impl<T: crate::reminders::ReminderStore + crate::inputs::InputStore + ActivityStore + crate::bets::BetStore> StoreParts
    for T
{
}

/// Activity times in memory, for the stores used in tests.
#[derive(Default)]
pub struct MemoryActivity(Mutex<Vec<(TaskId, String)>>);

impl ActivityStore for MemoryActivity {
    fn touch_activity(&self, id: &TaskId, at: &str) -> Result<(), AppError> {
        let mut all = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        all.retain(|(t, _)| t != id);
        all.push((id.clone(), at.to_owned()));
        Ok(())
    }

    fn last_activity(&self, id: &TaskId) -> Result<String, AppError> {
        let all = self.0.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().find(|(t, _)| t == id).map(|(_, a)| a.clone()).unwrap_or_default())
    }
}

/// The port that tells whether a terminal client is attached to a session.
pub trait ClientProbe: Send + Sync {
    /// True when any client is attached to the session with exactly this name, active or not.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when the query cannot run or runs past its time limit.
    fn has_clients(&self, name: &SessionName) -> Result<bool, AppError>;
}

/// What the idle stop needs from the daemon.
pub struct IdleConfig<'a> {
    /// Seconds without activity. The task must be older than this.
    pub secs: u64,
    pub clients: &'a dyn ClientProbe,
}

/// Reads the threshold text the daemon got in `LOBSTAH_IDLE_STOP_SECS`. Text that does not parse means the default.
#[must_use]
pub fn idle_secs(text: Option<&str>) -> u64 {
    text.and_then(|t| t.trim().parse().ok()).unwrap_or(IDLE_DEFAULT_SECS)
}

/// One task that was stopped, or in a dry run would be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdleStopped {
    pub task: TaskRecord,
    pub already_stopped: bool,
}

impl Tasks {
    /// Stops the idle sessions that a reminder woke, at most [`IDLE_BATCH_MAX`] candidates. See SPEC 68.9.
    /// Without a stored activity time older than `cfg.secs` a task is never touched.
    /// With `dry_run` it reports the same tasks and writes nothing. One failing task is logged and skipped.
    ///
    /// # Errors
    ///
    /// Fails when the task list cannot be read or `now` is not a time.
    pub fn stop_idle(&self, now: &str, dry_run: bool, cfg: &IdleConfig<'_>) -> Result<Vec<IdleStopped>, AppError> {
        let now_secs = search::epoch_secs(now).ok_or(AppError::InvalidInput("the time is not valid"))?;
        let found: Vec<TaskRecord> = self
            .store
            .list()?
            .into_iter()
            .filter(|t| self.is_candidate(t, now_secs, cfg.secs))
            .take(IDLE_BATCH_MAX)
            .collect();
        let mut stopped = Vec::new(); // no-mut: filled in the loop
        for task in found {
            match self.guard().and_then(|_changing| self.stop_one(cfg, &task.id, now_secs, dry_run)) {
                Ok(Some(item)) => stopped.push(item),
                Ok(None) => {}
                Err(_) => self.idle_log(&task, "failed, left alone"),
            }
        }
        Ok(stopped)
    }

    /// Every stored condition of rule 3. The live session itself is checked under the lock.
    fn is_candidate(&self, task: &TaskRecord, now_secs: i64, limit: u64) -> bool {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        // The compare ignores the offset and the fraction: only the daemon writes this time, in UTC.
        let old = |at: String| search::epoch_secs(&at).is_some_and(|a| now_secs.saturating_sub(a) > limit);
        task.lifecycle == Lifecycle::Open
            && task.turn == Turn::Waiting
            && task.runtime == Runtime::Live
            && task.recovery == Recovery::None
            && self.store.stop_when_idle(&task.id) == Ok(true)
            && self.store.last_activity(&task.id).is_ok_and(old)
    }

    /// One task, under the lock: reads it again, checks input and clients, then stops it.
    fn stop_one(
        &self,
        cfg: &IdleConfig<'_>,
        id: &TaskId,
        now_secs: i64,
        dry_run: bool,
    ) -> Result<Option<IdleStopped>, AppError> {
        let task = self.get_task(id.as_str())?;
        if !self.is_candidate(&task, now_secs, cfg.secs) || !self.session_alive(&task) {
            return Ok(None);
        }
        if self.store.pending_inputs(&task.id)? > 0 {
            return Ok(None);
        }
        // A failed or timed-out query is a skip, never a stop.
        if cfg.clients.has_clients(&task.tmux_session) != Ok(false) {
            return Ok(None);
        }
        if dry_run {
            return Ok(Some(IdleStopped { task, already_stopped: false }));
        }
        let (task, was_running) = self.stop_locked(task)?;
        if self.store.set_stop_when_idle(&task.id, false).is_err() {
            self.idle_log(&task, "stop flag clear failed");
        }
        Ok(Some(IdleStopped { task, already_stopped: !was_running }))
    }

    /// Records the activity time of the task. A failed write is logged and never fails the caller.
    pub(crate) fn stamp_activity(&self, task: &TaskRecord) {
        if self.store.touch_activity(&task.id, &self.clock.now()).is_err() {
            self.idle_log(task, "activity stamp failed");
        }
    }

    pub(crate) fn idle_log(&self, task: &TaskRecord, what: &str) {
        if let Some(log) = self.folders.as_ref().and_then(|p| p.log.as_ref()) {
            log(&format!("lobstah: idle stop {}: {what}", task.short_id));
        }
    }
}
