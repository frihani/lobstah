//! The run menu, the reopen card and the recover card: the shared parts, the seams and the tap entry.
//!
//! The tool passes `Desk` for the use cases and the old-card clearing. The adapter side and `Wire` are as in the
//! interaction cards. A tap loads its card by the channel of the tap before it acts. Any failure does nothing and
//! answers a fixed line.

use std::sync::Arc;

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::button::Action;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_core::state::Recovery;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, CardRow, Recovered, Sent, Target};

use super::recover::MarkDone;
use super::reopen::REOPEN;
use super::{MenuStore, Side, Tap, Wire};

pub const ANSWER_HANDLED: &str = "Already handled";
pub const ANSWER_NOT_RUN: &str = "Not run.";

/// The use cases and the direct calls the run and reopen cards need. The tool implements it.
pub trait Desk {
    /// Up to `max` recent commands of the task, newest first, as the run offer holds them.
    ///
    /// # Errors
    ///
    /// Fails as the use case fails.
    fn recent_commands(&self, task_id: &str, max: usize) -> Result<Vec<String>, AppError>;
    /// Runs one offered command in the live session of the task.
    ///
    /// # Errors
    ///
    /// Fails as the use case fails. The text of the error never holds the command.
    fn run_command(&self, task_id: &str, command: &str) -> Result<(), AppError>;
    /// Reopens the task and sends the text.
    ///
    /// # Errors
    ///
    /// Fails as the use case fails.
    fn reopen(&self, task_id: &str, text: &str) -> Result<Option<Sent>, AppError>;
    /// The id and the lifecycle of the task a selector names.
    ///
    /// # Errors
    ///
    /// Fails as the lookup fails.
    fn lifecycle(&self, selector: &str) -> Result<(String, Lifecycle), AppError>;
    /// The id, the lifecycle and the recovery state of the task a selector names.
    ///
    /// # Errors
    ///
    /// Fails as the lookup fails.
    fn recovery(&self, selector: &str) -> Result<(String, Lifecycle, Recovery), AppError>;
    /// The tasks that need recovery, each as a short id and a title shaped for a list.
    ///
    /// # Errors
    ///
    /// Fails as the use case fails.
    fn interrupted(&self) -> Result<Vec<(String, String)>, AppError>;
    /// Resumes the task with its stored session. The call takes the task id only and never replaces a live runtime.
    ///
    /// # Errors
    ///
    /// Fails as the use case fails.
    fn recover(&self, task_id: &str) -> Result<Recovered, AppError>;
    /// Marks the task done when it is open and interrupted, in one step.
    fn mark_done(&self, task_id: &str) -> MarkDone;
    /// Removes the buttons of the message of an old card.
    fn clear_card(&self, card: &CardRow);
    /// Writes one log line. The caller passes ids and fixed words only.
    fn log_line(&self, line: &str);
}

/// The run menu and the reopen card of one channel.
pub struct Menu {
    pub(super) side: Arc<dyn Side>,
    pub(super) store: Arc<dyn MenuStore>,
    now_ms: fn() -> i64,
    wake: Box<dyn Fn() + Send + Sync>,
}

/// True when the card shows at the place and message of the tap.
pub(super) fn shown_at(card: &CardRow, on: Option<&MessageRef>) -> bool {
    let Some(on) = on else { return false };
    card.surface.area == on.surface.area
        && card.surface.thread == on.surface.thread
        && card.message.as_ref() == Some(&on.id)
}

impl Menu {
    #[must_use]
    pub fn new(
        side: Arc<dyn Side>,
        store: Arc<dyn MenuStore>,
        now_ms: fn() -> i64,
        wake: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self { side, store, now_ms, wake }
    }

    pub(super) fn note(&self, desk: &dyn Desk, line: &str) {
        desk.log_line(&format!("{}: {line}", self.side.label()));
    }

    /// The message of a tap in this channel. Only the place and the id come from the tap.
    pub(super) fn at(&self, on: &MessageRef) -> MessageRef {
        let surface = SurfaceRef { channel: self.side.name().clone(), ..on.surface.clone() };
        MessageRef { surface, id: on.id.clone() }
    }

    /// Cancels the open cards of the task and kind, clears their buttons, then makes the new card.
    pub(super) fn replace(
        &self,
        desk: &dyn Desk,
        (task_id, kind): (&str, &str),
        at: &SurfaceRef,
        payload: &str,
    ) -> Result<i64, AppError> {
        for card in self.store.cancel_open(self.side.name(), task_id, kind)? {
            desk.clear_card(&card);
        }
        self.store.create(task_id, kind, at, payload, (self.now_ms)())
    }

    /// Makes an open card with no message yet. Returns its id.
    pub(super) fn make(&self, task_id: &str, kind: &str, at: &SurfaceRef, payload: &str) -> Result<i64, AppError> {
        self.store.create(task_id, kind, at, payload, (self.now_ms)())
    }

    /// Queues the card text with its keyboard for the place and wakes the send thread.
    pub(super) fn queue(&self, desk: &dyn Desk, at: &SurfaceRef, text: &str, keyboard: &str, card_id: i64) {
        let queued = self.side.place(at).is_some_and(|(area, thread)| {
            let to = Target { channel: self.side.name().clone(), area, thread };
            self.store.enqueue_card(&to, &Outgoing::new(text), keyboard, card_id, (self.now_ms)()).is_ok()
        });
        if queued {
            (self.wake)();
        } else {
            self.note(desk, "a card could not be queued");
        }
    }

    /// Handles a tap on a run or reopen card. Every tap gets one fixed answer.
    pub fn tap(&self, wire: &dyn Wire, desk: &dyn Desk, tap: &Tap) {
        let Some((action @ (Action::Run | Action::Recover), card, index)) = self.side.read(&tap.action) else {
            return wire.answer(ANSWER_HANDLED);
        };
        let Ok(id) = i64::try_from(card) else { return wire.answer(ANSWER_HANDLED) };
        let found = match self.store.find(self.side.name(), id) {
            Ok(found) => found,
            Err(_) => {
                self.note(desk, "the card lookup failed");
                return wire.answer(ANSWER_NOT_RUN);
            }
        };
        let on = tap.on.as_ref();
        match (action, found.as_ref()) {
            (Action::Recover, card) => self.recover_tap(wire, desk, (id, index), card, on),
            (_, Some(card)) if card.kind == REOPEN => self.reopen_tap(wire, desk, (id, index), card, on),
            (_, card) => self.run_tap(wire, desk, (id, index), card, on),
        }
    }
}
