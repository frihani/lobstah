//! `send_input`: routes a text into a task. Delivers the queue when a turn ends. Matches markers on a prompt.
//!
//! Lock order: the one `changing` lock, then the store's own lock. Every entry point here runs under `changing`
//! (`send_input` takes it; the hook path already holds it). The paste runs under that lock. Each tmux call has
//! a 5 second limit. A hook never pastes: it schedules the delivery (see `delayed`).
//!
//! Delivery is at most once: the input is claimed (written `DELIVERED`, only if still `QUEUED`) before the paste,
//! and a daemon stop between the claim and the paste loses that input. Only a failure before any text can reach
//! the pane (the load step or the text check) writes the row `QUEUED` again. If that write fails, the input is lost.
//! A failed or timed-out paste or Enter step counts as delivered: the row stays `DELIVERED` and is never pasted again.
//! If the claim fails, nothing is pasted and the row stays queued.
//! Nothing retries on a timer: the next send, `Stop` or session start tries the oldest input again.
//! No input text reaches a log or an error.

use crate::delayed::Kind;
use crate::errors::{AppError, PasteError};
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use crate::turns::TURN_TEXT_MAX;
use lobstah_core::input::{self, QUEUE_MAX, Route};
use lobstah_core::recover::recovery_after_hook;
use lobstah_core::state::{Recovery, Runtime, States, Turn};
use lobstah_core::task::Lifecycle;

/// What a send did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// The text went into the pane.
    Injected,
    /// The text waits. `pending` counts the inputs of the task, this one included.
    Queued { pending: usize },
    /// As `Queued`, and the last turn failed (route `queue_with_error`). The retry offer is not built.
    QueuedWithError { pending: usize },
    /// The paste failed before any text could reach the pane. The text stays queued, and `pending` counts it.
    PasteFailed { pending: usize },
    /// The paste failed before any text reached the pane and the requeue write failed, so the input is lost.
    Lost,
    /// The route is not built or not allowed. Nothing was stored.
    Refused(Route),
}

/// One try to deliver the oldest input.
pub(crate) enum Delivery {
    /// No input waits, or the claim changed no row.
    Empty,
    /// A store read or the claim write failed. Nothing was pasted.
    Storage,
    Done(i64),
    /// The paste failed before any text could reach the pane. The row is queued again, or lost if that write failed.
    Failed,
    /// As `Failed`, and the write that queues the row again failed too: the input is lost.
    Lost,
    /// The paste or Enter step failed after the text may have reached the pane. The row stays `DELIVERED`.
    Uncertain,
}

impl Tasks {
    /// Sends a text into a task: paste it now, or queue it. See SPEC 22.
    ///
    /// The routes `needs_reopen`, `needs_recovery` and `resume_then_inject` are refused and write nothing.
    /// A paste first queues the text, then pastes the oldest input, so a text refused before the pane loses nothing. A row can still be lost: see the module doc.
    ///
    /// # Errors
    ///
    /// Fails with the selector errors of `get_task`, [`AppError::InvalidInput`] for a bad text or source or a full
    /// queue, and [`AppError::Storage`].
    pub fn send_input(&self, selector: &str, text: &str, source: &str) -> Result<Sent, AppError> {
        if !input::source_ok(source) {
            return Err(AppError::InvalidInput("the source must be desktop, telegram, reminder or recovery"));
        }
        if !input::text_ok(text, TURN_TEXT_MAX) {
            return Err(AppError::InvalidInput("the text is empty, too long or has a control character"));
        }
        let _changing = self.guard()?;
        self.send_locked(selector, text, source)
    }

    /// The send step. The caller holds the lock and has checked the source and the text.
    pub(crate) fn send_locked(&self, selector: &str, text: &str, source: &str) -> Result<Sent, AppError> {
        let task = self.get_task(selector)?;
        let route = input::route(task.lifecycle, task.recovery, task.turn, task.runtime);
        if matches!(route, Route::NeedsReopen | Route::NeedsRecovery | Route::ResumeThenInject) {
            return Ok(Sent::Refused(route));
        }
        let now = self.clock.now();
        let Some((id, pending)) = self.store.queue_input(&task.id, text, source, &now, QUEUE_MAX)? else {
            return Err(AppError::InvalidInput("the task already has 100 pending inputs"));
        };
        match route {
            Route::Inject => {}
            Route::QueueWithError => return Ok(Sent::QueuedWithError { pending }),
            _ => return Ok(Sent::Queued { pending }),
        }
        match self.deliver_head(&task) {
            Delivery::Done(first) => {
                // A pending delivery must not paste after this one.
                self.cancel_delivery(&task.id);
                // Claude works on the pasted text, so a second send queues. Only a prompt hook or `esc` clears it. `sync` acts only when the session is gone, and then writes ERROR.
                let now = self.clock.now();
                if self.store.set_states(&task.id, task.runtime, Turn::Working, &now).is_err() {
                    self.input_log(&task, "turn write failed");
                }
                if first == id {
                    self.stamp_activity(&task);
                    Ok(Sent::Injected)
                } else {
                    Ok(Sent::Queued { pending: self.store.pending_inputs(&task.id)? })
                }
            }
            Delivery::Empty => Ok(Sent::Queued { pending: self.store.pending_inputs(&task.id)? }),
            Delivery::Storage => Err(AppError::Storage),
            Delivery::Failed => Ok(Sent::PasteFailed { pending: self.store.pending_inputs(&task.id)? }),
            Delivery::Lost => Ok(Sent::Lost),
            // The turn stays WAITING: if Enter failed the text sits in the input box and Claude is idle. A prompt hook sets WORKING if it ran.
            // The text may have been submitted, so a pending delivery must not paste after it.
            Delivery::Uncertain => {
                self.cancel_delivery(&task.id);
                Err(AppError::Runtime)
            }
        }
    }

    /// Claims the oldest pending input, then pastes it and records its marker. See the module doc.
    pub(crate) fn deliver_head(&self, task: &TaskRecord) -> Delivery {
        let next = match self.store.next_input(&task.id) {
            Ok(Some(next)) => next,
            Ok(None) => return Delivery::Empty,
            Err(_) => return Delivery::Storage,
        };
        let now = self.clock.now();
        match self.store.claim_input(&task.id, next.id, &now) {
            Ok(true) => {}
            Ok(false) => return Delivery::Empty,
            Err(_) => {
                self.input_log(task, "claim failed");
                return Delivery::Storage;
            }
        }
        match self.tmux.paste_text(&task.tmux_session, &next.text) {
            Ok(()) => {}
            Err(PasteError::NothingSent(_)) => {
                let kept = matches!(self.store.requeue_input(&task.id, next.id), Ok(true));
                self.input_log(task, if kept { "paste failed" } else { "paste failed, input lost" });
                return if kept { Delivery::Failed } else { Delivery::Lost };
            }
            Err(PasteError::MaybeSent) => {
                self.input_log(task, "paste uncertain");
                return Delivery::Uncertain;
            }
        }
        if self.store.add_marker(&task.id, &input::normalize(&next.text), &next.source, &now).is_err() {
            self.input_log(task, "marker write failed");
        }
        self.drop_expired_markers(task, &now);
        if next.source == "telegram" {
            self.notifier.input_delivered(&task.id);
        }
        Delivery::Done(next.id)
    }

    /// Removes the expired markers of the task.
    fn drop_expired_markers(&self, task: &TaskRecord, now: &str) {
        for m in self.store.markers(&task.id).unwrap_or_default() {
            if input::marker_expired(&m.created_at, now) {
                self.store.remove_marker(m.id).ok();
            }
        }
    }

    /// On `Stop`: if input waits, schedules the paste of the next one and keeps the turn `WORKING`. Else returns `next` unchanged.
    pub(crate) fn after_stop(&self, task: &TaskRecord, next: States) -> States {
        let clean =
            task.lifecycle == Lifecycle::Open && recovery_after_hook(task.recovery, next.runtime) == Recovery::None;
        if next.turn != Turn::Waiting || next.runtime != Runtime::Live || !clean {
            return next;
        }
        if !matches!(self.store.next_input(&task.id), Ok(Some(_))) {
            return next;
        }
        // The turn stays WORKING while the paste waits, so a second send queues. A failed paste sets WAITING.
        self.schedule(task, Kind::Stop);
        States { turn: Turn::Working, ..next }
    }

    /// On `UserPromptSubmit`: removes the marker that matches the reported prompt and returns its source.
    /// Expired markers of the task are removed too. `None` means a typed prompt.
    pub(crate) fn consume_marker(&self, task: &TaskRecord, prompt: &str) -> Option<String> {
        let now = self.clock.now();
        let key = input::marker_text(prompt);
        let mut found = None; // no-mut: set once, in the loop
        for m in self.store.markers(&task.id).ok()? {
            if input::marker_expired(&m.created_at, &now) {
                self.store.remove_marker(m.id).ok();
            } else if found.is_none() && m.text == key {
                self.store.remove_marker(m.id).ok();
                found = Some(m.source);
            }
        }
        found
    }

    /// How many inputs wait for the task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn pending_inputs(&self, task: &TaskRecord) -> Result<usize, AppError> {
        self.store.pending_inputs(&task.id)
    }

    pub(crate) fn input_log(&self, task: &TaskRecord, what: &str) {
        if let Some(log) = self.folders.as_ref().and_then(|p| p.log.as_ref()) {
            log(&format!("lobstah: input: {what} for task {}", task.short_id));
        }
    }
}
