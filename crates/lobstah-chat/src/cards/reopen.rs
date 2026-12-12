//! The reopen card (SPEC 30): a text for a done or archived task asks first, and the tap decides.
//!
//! One open reopen card per task: a newer text cancels the older card, so one tap never sends two texts.
//! The text sits in the card payload, local only. It is never logged, never in an action id, never sent back.

use lobstah_core::channel::button::Action;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, CardRow, Sent};

use super::menu::{ANSWER_HANDLED, Desk, Menu, shown_at};
use super::{Side, Wire};

pub const DONE_LINE: &str = "This task is marked done.";
pub const ARCHIVED_LINE: &str = "This task is archived.";
pub const REOPEN_LABEL: &str = "Reopen & Continue";
pub const CANCEL_LABEL: &str = "Cancel";
pub const ANSWER_REOPENED: &str = "Reopened.";
pub const ANSWER_CANCELLED: &str = "Not reopened. Nothing was sent.";
pub const REOPEN_FAILED: &str = "Lobstah could not reopen this task. Nothing was sent.";
pub const ANSWER_FULL: &str = "This task has too many queued messages. Nothing was sent. The task is not reopened. This card is used. Send the text again later.";
pub const ANSWER_NOT_QUEUED: &str = "Reopened. Lobstah could not queue your message. Send it again.";
pub const ANSWER_NOT_STARTED: &str = "Reopened. Claude did not start. Your message is queued.";

/// The kind name of a reopen card.
pub const REOPEN: &str = "reopen";
/// The button index of `Reopen & Continue`.
pub const REOPEN_INDEX: u32 = 0;
/// The button index of `Cancel`.
pub const CANCEL_INDEX: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReopenDecision {
    /// Nothing changes. The tap is answered "Already handled".
    Handled,
    /// Take this card, reopen the task and send the stored text.
    Reopen { card_id: i64 },
    /// Take this card and send nothing.
    Cancel { card_id: i64 },
}

/// The two buttons of a reopen card. Empty when the channel cannot make an id.
#[must_use]
pub fn reopen_keyboard(side: &dyn Side, id: i64) -> String {
    let card = u64::try_from(id).unwrap_or(0);
    match (side.action(Action::Run, card, REOPEN_INDEX), side.action(Action::Run, card, CANCEL_INDEX)) {
        (Some(reopen), Some(cancel)) => side.keyboard(&[(REOPEN_LABEL, &reopen), (CANCEL_LABEL, &cancel)]),
        _ => String::new(),
    }
}

/// The decision for one tap on a card as stored. It reads no store.
pub(super) fn decide_reopen(
    card_id: i64,
    index: u32,
    card: Option<&CardRow>,
    on: Option<&MessageRef>,
) -> ReopenDecision {
    let Some(card) = card else { return ReopenDecision::Handled };
    let here = card.id == card_id && card.kind == REOPEN && card.state == "open" && shown_at(card, on);
    match (here, index) {
        (true, REOPEN_INDEX) => ReopenDecision::Reopen { card_id },
        (true, CANCEL_INDEX) => ReopenDecision::Cancel { card_id },
        _ => ReopenDecision::Handled,
    }
}

/// The toast and the optional line in the card place for the result of a reopen. It reads no store.
#[must_use]
pub fn reopen_reply(done: &Result<Option<Sent>, AppError>) -> (&'static str, Option<&'static str>) {
    match done {
        Ok(Some(Sent::Queued { .. } | Sent::Injected)) => (ANSWER_REOPENED, None),
        Ok(None) | Err(AppError::NotFound) => (ANSWER_HANDLED, None),
        Ok(Some(Sent::QueuedWithError { .. } | Sent::PasteFailed { .. })) => {
            (ANSWER_NOT_STARTED, Some(ANSWER_NOT_STARTED))
        }
        Ok(Some(Sent::Lost)) => (ANSWER_NOT_QUEUED, Some(ANSWER_NOT_QUEUED)),
        Ok(Some(Sent::Refused(_))) => (ANSWER_FULL, Some(ANSWER_FULL)),
        Err(_) => (ANSWER_CANCELLED, Some(REOPEN_FAILED)),
    }
}

impl Menu {
    /// A text for a done or archived task: one card with the text kept locally and two buttons.
    ///
    /// # Errors
    ///
    /// Fails when the task is not found or the card cannot be made. The caller says its failure line.
    pub fn ask_reopen(&self, desk: &dyn Desk, at: &SurfaceRef, selector: &str, text: &str) -> Result<(), AppError> {
        let (task_id, lifecycle) = desk.lifecycle(selector)?;
        let line = if lifecycle == Lifecycle::Archived { ARCHIVED_LINE } else { DONE_LINE };
        let card_id = self.replace(desk, (&task_id, REOPEN), at, text)?;
        let keyboard = reopen_keyboard(&*self.side, card_id);
        if keyboard.is_empty() {
            return Err(AppError::Storage);
        }
        self.queue(desk, at, line, &keyboard, card_id);
        Ok(())
    }

    pub(super) fn reopen_tap(
        &self,
        wire: &dyn Wire,
        desk: &dyn Desk,
        (id, index): (i64, u32),
        card: &CardRow,
        on: Option<&MessageRef>,
    ) {
        let (card_id, reopen) = match (decide_reopen(id, index, Some(card), on), on) {
            (ReopenDecision::Reopen { card_id }, Some(_)) => (card_id, true),
            (ReopenDecision::Cancel { card_id }, Some(_)) => (card_id, false),
            _ => return wire.answer(ANSWER_HANDLED),
        };
        let Some(on) = on else { return wire.answer(ANSWER_HANDLED) };
        let row = match self.store.take(card_id, &self.at(on)) {
            Ok(Some(row)) => row,
            Ok(None) => return wire.answer(ANSWER_HANDLED),
            Err(_) => {
                self.note(desk, "the card take failed");
                return wire.answer(ANSWER_CANCELLED);
            }
        };
        wire.clear();
        if !reopen {
            return wire.answer(ANSWER_CANCELLED);
        }
        let (answer, said) = reopen_reply(&desk.reopen(&row.task_id, &row.payload));
        wire.answer(answer);
        if let Some(line) = said {
            wire.say_card(&row, line);
        }
    }
}
