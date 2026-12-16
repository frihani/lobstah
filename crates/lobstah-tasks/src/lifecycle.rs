//! Done, archive, reopen, delete and stop.

use crate::deliver::Sent;
use crate::errors::AppError;
use crate::notify::phase_of;
use crate::ports::{Force, Moved, TaskRecord};
use crate::tasks::Tasks;
use lobstah_core::input::{QUEUE_MAX, Route};
use lobstah_core::state::{Recovery, Runtime, States, end_turn, needs_force, stop_states};
use lobstah_core::task::{Action, Lifecycle, transition};

const NEEDS_FULL_ID: AppError = AppError::InvalidInput("a confirmed delete needs the full task id");

/// What `delete_task` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deleted {
    /// Nothing was removed. The caller must confirm.
    Preview(TaskRecord),
    /// The task and its session are gone.
    Removed(TaskRecord),
}

/// What `complete_if_interrupted` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closed {
    /// The task is not open interrupted work with an interrupted runtime. Nothing changed.
    NotNeeded,
    /// The task was completed.
    Done(Box<Moved>),
}

impl Tasks {
    /// Completes an open task whose work was interrupted and whose runtime is `INTERRUPTED`, and nothing else.
    /// The check and the completion run under one lock, so a recover that starts the runtime cannot be killed.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error. A task that fails the check is `Closed::NotNeeded`, not an error.
    pub fn complete_if_interrupted(&self, selector: &str) -> Result<Closed, AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        let needed = task.lifecycle == Lifecycle::Open
            && task.recovery == Recovery::InterruptedWork
            && task.runtime == Runtime::Interrupted;
        if !needed {
            return Ok(Closed::NotNeeded);
        }
        self.apply_locked(task.id.as_str(), Action::MarkDone, Force::Yes).map(|moved| Closed::Done(Box::new(moved)))
    }

    /// Marks the task done and stops its session. The runtime becomes `NONE`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidTransition`] for an archived task, [`AppError::Working`] when the
    /// turn is `WORKING` and `force` is `No`, or with the lookup or store error.
    pub fn complete_task(&self, selector: &str, force: Force) -> Result<Moved, AppError> {
        let moved = self.apply(selector, Action::MarkDone, force)?;
        // The recover card says its own line, so only this path tells the topic.
        if moved.changed {
            self.notifier.task_done(&moved.task.id);
        }
        Ok(moved)
    }

    /// Archives the task and stops its session. The runtime becomes `NONE`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Working`] when the turn is `WORKING` and `force` is `No`, or with the lookup or store error.
    pub fn archive_task(&self, selector: &str, force: Force) -> Result<Moved, AppError> {
        self.apply(selector, Action::Archive, force)
    }

    /// Moves a done or archived task back to open. The session is not started again.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error.
    pub fn reopen_task(&self, selector: &str) -> Result<Moved, AppError> {
        self.apply(selector, Action::Reopen, Force::No)
    }

    /// Reopens a done or archived task, queues the text, then resumes the session. The paste waits for `SessionStart`.
    /// The cap is checked before the reopen. The outcome is `None` when the task is already open, else:
    /// `Refused(Queue)` for a full queue, with nothing changed; `Lost` when the task reopened but the queue write failed;
    /// `Queued` when it reopened, queued and resumed; `QueuedWithError` when the resume failed and the text stays queued.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for a bad source or text, and with the lookup or store error.
    pub fn reopen_with_input(&self, selector: &str, text: &str, source: &str) -> Result<Option<Sent>, AppError> {
        if !lobstah_core::input::source_ok(source) {
            return Err(AppError::InvalidInput("the source must be desktop, telegram, reminder or recovery"));
        }
        if !lobstah_core::input::text_ok(text, crate::turns::TURN_TEXT_MAX) {
            return Err(AppError::InvalidInput("the text is empty, too long or has a control character"));
        }
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        if task.lifecycle == Lifecycle::Open {
            return Ok(None);
        }
        if self.store.pending_inputs(&task.id)? >= QUEUE_MAX {
            return Ok(Some(Sent::Refused(Route::Queue)));
        }
        self.apply_locked(task.id.as_str(), Action::Reopen, Force::No)?;
        let now = self.clock.now();
        let Ok(Some((_, pending))) = self.store.queue_input(&task.id, text, source, &now, QUEUE_MAX) else {
            self.input_log(&task, "reopened, the input was not queued");
            return Ok(Some(Sent::Lost));
        };
        if self.attach_locked(task.id.as_str(), false).is_err() {
            self.input_log(&task, "resume failed, the input stays queued");
            return Ok(Some(Sent::QueuedWithError { pending }));
        }
        Ok(Some(Sent::Queued { pending }))
    }

    /// Queues the text of an open task that has no live Claude, then resumes the stored session. The paste waits for `SessionStart`.
    /// Any other route is `Refused` and changes nothing. `Queued` when it queued and resumed; `QueuedWithError` when the resume failed
    /// and the text stays queued.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for a bad source or text or a full queue, and with the lookup or store error.
    pub fn resume_with_input(&self, selector: &str, text: &str, source: &str) -> Result<Sent, AppError> {
        if !lobstah_core::input::source_ok(source) {
            return Err(AppError::InvalidInput("the source must be desktop, telegram, reminder or recovery"));
        }
        if !lobstah_core::input::text_ok(text, crate::turns::TURN_TEXT_MAX) {
            return Err(AppError::InvalidInput("the text is empty, too long or has a control character"));
        }
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        let route = lobstah_core::input::route(task.lifecycle, task.recovery, task.turn, task.runtime);
        if route != Route::ResumeThenInject {
            return Ok(Sent::Refused(route));
        }
        let now = self.clock.now();
        let Some((_, pending)) = self.store.queue_input(&task.id, text, source, &now, QUEUE_MAX)? else {
            return Err(AppError::InvalidInput("the task already has 100 pending inputs"));
        };
        if self.attach_locked(task.id.as_str(), false).is_err() {
            self.input_log(&task, "resume failed, the input stays queued");
            return Ok(Sent::QueuedWithError { pending });
        }
        Ok(Sent::Queued { pending })
    }

    pub(crate) fn apply(&self, selector: &str, action: Action, force: Force) -> Result<Moved, AppError> {
        let _changing = self.guard()?;
        self.apply_locked(selector, action, force)
    }

    /// The transition step. The caller holds the lock.
    pub(crate) fn apply_locked(&self, selector: &str, action: Action, force: Force) -> Result<Moved, AppError> {
        let task = self.get_task(selector)?;
        let outcome = transition(task.lifecycle, action).map_err(|_| AppError::InvalidTransition)?;
        let to = outcome.state();
        if to == task.lifecycle {
            return Ok(Moved { task, changed: false });
        }
        let finishing = action != Action::Reopen;
        if finishing && force == Force::No && needs_force(States { runtime: task.runtime, turn: task.turn }) {
            return Err(AppError::Working);
        }
        let now = self.clock.now();
        if !finishing {
            self.store.set_lifecycle(&task.id, to, &now)?;
            self.restore_folder(&task);
            self.mark_file(&task, false, &now);
            self.notifier.surface_changed(&task.id, &task.title, phase_of(to));
            return Ok(Moved { task: TaskRecord { lifecycle: to, updated_at: now, ..task }, changed: true });
        }
        // One write: a finished task has no runtime and no turn in flight. Save first, then stop the session.
        let turn = end_turn(task.turn);
        self.store.set_ended(&task.id, to, Runtime::None, turn, &now)?;
        self.close_turn_record(&task, None, &now);
        // Both are optional: the state is saved, and a failure here never fails the action.
        if action == Action::Archive {
            self.store.delete_replies(&task.id).ok();
            self.archive_folder(&task, &now);
        } else {
            self.mark_file(&task, true, &now);
        }
        let finished = TaskRecord { lifecycle: to, runtime: Runtime::None, turn, updated_at: now, ..task };
        let finished = self.apply_pending_title(finished);
        // Best effort: the state is saved, and the session may already be gone.
        let _ = self.tmux.kill_session(&finished.tmux_session);
        self.notifier.surface_changed(&finished.id, &finished.title, phase_of(to));
        Ok(Moved { task: finished, changed: true })
    }

    /// Without `confirm`, returns the task and changes nothing. With it, kills the task's
    /// session by its exact stored name, then removes the task. A confirmed call needs the full task id.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error, with [`AppError::InvalidInput`] when a confirmed selector is not the full id, with [`AppError::Working`] when the turn is `WORKING`
    /// and `force` is `No`, and with [`AppError::Runtime`] when the
    /// session cannot be killed and still exists. The task is then kept.
    pub fn delete_task(&self, selector: &str, confirm: bool, force: Force) -> Result<Deleted, AppError> {
        let _changing = self.guard()?;
        let task = match self.get_task(selector) {
            Err(AppError::Ambiguous) if confirm => return Err(NEEDS_FULL_ID),
            found => found?,
        };
        if !confirm {
            return Ok(Deleted::Preview(task));
        }
        if task.id.as_str() != selector.trim() {
            return Err(NEEDS_FULL_ID);
        }
        if force == Force::No && needs_force(States { runtime: task.runtime, turn: task.turn }) {
            return Err(AppError::Working);
        }
        self.remove_locked(&task)?;
        Ok(Deleted::Removed(task))
    }

    /// The steps of a delete, for a caller that holds the lock: kill the exact session, then remove the rows.
    /// A failed kill of a session that still exists keeps the rows. The task folder is never touched.
    pub(crate) fn remove_locked(&self, task: &TaskRecord) -> Result<(), AppError> {
        if let Err(e) = self.tmux.kill_session(&task.tmux_session)
            && self.tmux.has_session(&task.tmux_session)?
        {
            return Err(e);
        }
        // The farewell is queued under the guard, before the cascade removes the topic row.
        self.notifier.task_deleted(&task.id, &task.title);
        self.store.delete(&task.id)
    }

    /// Tells whether the task's session exists: an open task with a `Starting` or `Live` runtime and a tmux session.
    ///
    /// This costs one tmux call per such task, which is fine for a local list. A tmux failure counts as not alive, which only shows in the list and changes no state.
    pub fn session_alive(&self, task: &TaskRecord) -> bool {
        task.lifecycle == Lifecycle::Open
            && matches!(task.runtime, Runtime::Starting | Runtime::Live)
            && self.tmux.has_session(&task.tmux_session).unwrap_or(false)
    }

    /// Stops the session and keeps the task open. The runtime becomes `PAUSED` and a working turn ends.
    ///
    /// The state is saved in one write, then the session is killed by its exact stored name. A repeat on a
    /// task with no session succeeds. No `force` is needed: the task stays open and can resume.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error.
    pub fn stop_task(&self, selector: &str) -> Result<TaskRecord, AppError> {
        self.stop_report(selector).map(|(task, _)| task)
    }

    /// Like [`Tasks::stop_task`], and tells whether a runtime was running (`STARTING` or `LIVE`) before the stop.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error.
    pub fn stop_report(&self, selector: &str) -> Result<(TaskRecord, bool), AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        let stopped = self.stop_locked(task)?;
        // A stale idle flag must not stop a session the person resumes later.
        if self.store.set_stop_when_idle(&stopped.0.id, false).is_err() {
            self.idle_log(&stopped.0, "stop flag clear failed");
        }
        Ok(stopped)
    }

    /// The stop step on a task already read. The caller holds the lock.
    ///
    /// A stop that changes no state writes nothing and keeps `updated_at`.
    pub(crate) fn stop_locked(&self, task: TaskRecord) -> Result<(TaskRecord, bool), AppError> {
        let next = stop_states(States { runtime: task.runtime, turn: task.turn });
        let changed = (next.runtime, next.turn) != (task.runtime, task.turn);
        let now = if changed { self.clock.now() } else { task.updated_at.clone() };
        if changed {
            self.store.set_states(&task.id, next.runtime, next.turn, &now)?;
        }
        self.cancel_delivery(&task.id);
        self.close_turn_record(&task, None, &now);
        // Best effort: the state is saved, and the session may already be gone.
        let _ = self.tmux.kill_session(&task.tmux_session);
        let was_running = matches!(task.runtime, Runtime::Starting | Runtime::Live);
        Ok((TaskRecord { runtime: next.runtime, turn: next.turn, updated_at: now, ..task }, was_running))
    }
}
