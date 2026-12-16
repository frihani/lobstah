//! Runtime reports and Claude hook events.

use crate::commands::REPLIES_KEPT;
use crate::errors::AppError;
use crate::ports::{HookEvent, RuntimeInfo, TaskRecord};
use crate::tasks::Tasks;
use crate::turns::in_flight;
use lobstah_core::channel::Phase;
use lobstah_core::derive;
use lobstah_core::ids::{RuntimeId, TaskId};
use lobstah_core::naming;
use lobstah_core::recover::recovery_after_hook;
use lobstah_core::state::{ExitEffect, ExitStatus, HookKind, Runtime, States, Turn, apply_hook, on_exit};
use lobstah_core::task::Lifecycle;

/// A session that just went `Live` waits for input. A turn the old process had open died with it.
fn after_session_start(kind: HookKind, before: States, next: States) -> States {
    let cut_off = matches!(before.turn, Turn::Working | Turn::Question | Turn::Permission);
    if matches!(kind, HookKind::SessionStart) && before.runtime == Runtime::Starting && cut_off {
        States { turn: Turn::Waiting, ..next }
    } else {
        next
    }
}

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
        let mut finished = false; // no-mut: set by the one arm that marks the task done
        let written = match on_exit(States { runtime: task.runtime, turn: task.turn }, status) {
            ExitEffect::Nothing => return Ok(()),
            ExitEffect::Ended { done: true, turn } if task.lifecycle == Lifecycle::Open => {
                finished = true;
                self.store.set_ended(&task.id, Lifecycle::Done, Runtime::None, turn, &self.clock.now())
            }
            ExitEffect::Ended { turn, .. } => self.store.set_states(&task.id, Runtime::None, turn, &self.clock.now()),
        };
        if written.is_ok() {
            self.close_turn_record(task, None, &self.clock.now());
            self.notifier.turn_ended(&task.id);
            if finished {
                self.notifier.surface_changed(&task.id, &task.title, Phase::Done);
                self.notifier.task_done(&task.id);
            }
        }
        written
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
        if matches {
            self.stamp_activity(task);
        }
        // Only the task's own session names it, as only its own session moves the turn.
        let prompt = event.prompt.as_deref().filter(|_| matches && event.name == "UserPromptSubmit");
        if let Some(prompt) = prompt {
            if !prompt.trim().is_empty() {
                self.open_turn_record(task, prompt, &self.clock.now());
            }
            self.promote_from_prompt(task, &all, prompt, &self.clock.now())?;
            self.clear_idle_flag(task, self.consume_marker(task, prompt).as_deref());
            self.cancel_delivery(&task.id);
            self.clear_shown(&task.id);
        }
        if matches && matches!(event.name.as_str(), "UserPromptSubmit" | "Stop" | "StopFailure") {
            self.notifier.turn_ended(&task.id);
        }
        // The reply is optional: a failed write never stops the turn change below.
        let reply = event.reply.as_deref().filter(|r| matches && event.name == "Stop" && !r.trim().is_empty());
        // A Stop takes the displayed mark even with no text, so the mark never leaks into the next turn.
        let shown = matches && event.name == "Stop" && self.take_shown(&task.id, reply.unwrap_or_default());
        if let Some(reply) = reply {
            self.store.add_reply(&task.id, reply, &self.clock.now(), REPLIES_KEPT).ok();
            if !shown {
                self.mirror_reply(task, reply);
            }
        }
        if matches && event.name == "StopFailure" {
            // A queued input stays queued: nothing is delivered into an ERROR turn. A pending delay is cancelled.
            self.cancel_delivery(&task.id);
            self.fail_turn(task)?;
            return self.end_recovery(task, task.runtime, &self.clock.now());
        }
        if matches && event.name == "Stop" {
            self.close_turn_record(task, Some(event.reply.as_deref().unwrap_or_default()), &self.clock.now());
        }
        if matches && event.name == "SessionStart" {
            self.cache_session_title(task, event);
        }
        let now_states = States { runtime: task.runtime, turn: task.turn };
        let kind = HookKind::from_name(&event.name);
        match apply_hook(kind, now_states, matches).map(|next| after_session_start(kind, now_states, next)) {
            Some(next) => {
                let next = match event.name.as_str() {
                    "Stop" if matches => self.after_stop(task, next),
                    "SessionStart" if matches => self.after_start(task, now_states, next),
                    _ => next,
                };
                let now = self.clock.now();
                self.store.set_states(&task.id, next.runtime, next.turn, &now)?;
                if !in_flight(next.turn) {
                    self.close_turn_record(task, None, &now);
                }
                self.end_recovery(task, next.runtime, &now)
            }
            None => Ok(()),
        }
    }

    /// Claude reporting again ends RECOVERING. The `StopFailure` path runs it too: the session answered, so it is live.
    fn end_recovery(&self, task: &TaskRecord, runtime: Runtime, now: &str) -> Result<(), AppError> {
        let recovery = recovery_after_hook(task.recovery, runtime);
        if recovery == task.recovery {
            return Ok(());
        }
        let info =
            RuntimeInfo { runtime_id: task.runtime_id.clone(), runtime, recovery, claude_started: task.claude_started };
        self.store.set_runtime(&task.id, &info, now)
    }

    /// Gives a provisional task the title and slug its first prompt derives. The bounded prompt is stored for `task.md`.
    fn promote_from_prompt(
        &self,
        task: &TaskRecord,
        all: &[TaskRecord],
        prompt: &str,
        now: &str,
    ) -> Result<(), AppError> {
        let short = task.short_id.as_str();
        let Some(title) = derive::derive_title(prompt) else { return Ok(()) };
        let taken: Vec<&str> = all.iter().filter(|t| t.id != task.id).map(|t| t.slug.as_str()).collect();
        let slug = naming::unique_slug(&naming::slug(&title, short), short, &taken);
        if self.store.promote(&task.id, &title, &slug, now)? {
            // The prompt, the path and the folder are optional and the daemon has no warning log, so a failure is dropped.
            self.store.set_first_prompt(&task.id, derive::bounded(prompt, derive::PROMPT_MAX_BYTES)).ok();
            self.notifier.surface_changed(&task.id, &title, Phase::Active);
            self.plan_folder(task, &slug).ok();
            self.make_folder_if_always(&TaskRecord { title, slug, ..task.clone() });
        }
        Ok(())
    }
}
