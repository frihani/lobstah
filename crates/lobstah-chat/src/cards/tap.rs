//! The tap on a card.
//!
//! Order: read the action, load the row by the channel of the tap, validate it without a write, resolve with one
//! conditional update, clear the buttons, then say one fixed line. A tap that loses is answered "Already answered."
//! and changes nothing. Any failure is no decision. A `Perm` button belongs to a permission or a plan card, by the
//! kind of the stored row. A `Question` button belongs to a question card.

use lobstah_core::channel::button::Action;
use lobstah_core::channel::ids::ActionId;
use lobstah_core::channel::permission::{ALLOWED_LINE, ANSWERED_LINE, DENIED_LINE};
use lobstah_core::channel::surface::MessageRef;
use lobstah_tasks::{CardRow, InteractionRow};

use super::{ALLOW_INDEX, ANSWER_HANDLED, DENY_INDEX, Desk, Menu, Permission};

/// The replies of one tap. The adapter side holds the platform token and the place of the tap.
pub trait Wire {
    /// Answers the tap with a fixed line.
    fn answer(&self, line: &str);
    /// Removes the buttons of the tapped message.
    fn clear(&self);
    /// Says a fixed line in the place of the card.
    fn say(&self, row: &InteractionRow, line: &str);
    /// Says a fixed line in the place of a run or reopen card.
    fn say_card(&self, card: &CardRow, line: &str);
    /// Moves the turn of the task on from the permission wait. False when that failed.
    fn turn_answered(&self, task_id: &str) -> bool;
    /// Moves the turn of the task on from the question wait. False when that failed. A question wait has its own
    /// turn state, so the permission move does not fit.
    fn question_answered(&self, task_id: &str) -> bool;
}

/// One tap from an allowed sender.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tap {
    /// The id of the tapped button.
    pub action: ActionId,
    /// The message that holds the button. `None` when the tap has no place a card can match.
    pub on: Option<MessageRef>,
}

/// True when the card is open at the place and message of the tap. A cleared card never matches.
pub(super) fn here(row: &InteractionRow, on: Option<&MessageRef>) -> bool {
    let Some(on) = on else { return false };
    !row.cleared
        && row.area.as_ref() == Some(&on.surface.area)
        && row.thread.as_ref() == Some(&on.surface.thread)
        && row.message.as_ref() == Some(&on.id)
}

/// The answer a tap asks for: `Some(true)` allows, `Some(false)` denies, `None` changes nothing.
/// It reads no store. The row must be a pending permission, not past its expiry, on the card message of the tap.
#[must_use]
pub fn decide(
    card_id: u64,
    index: u32,
    row: Option<&InteractionRow>,
    on: Option<&MessageRef>,
    now: i64,
) -> Option<bool> {
    let row = row?;
    let ok = row.kind == "permission"
        && row.state == "pending"
        && now < row.expires_at
        && Some(row.id) == i64::try_from(card_id).ok()
        && here(row, on);
    match index {
        ALLOW_INDEX if ok => Some(true),
        DENY_INDEX if ok => Some(false),
        _ => None,
    }
}

/// Sends a tap to its flow by the action of the button. An action no flow here owns changes nothing.
pub fn route(perm: &Permission, menu: &Menu, wire: &dyn Wire, desk: &dyn Desk, tap: &Tap) {
    match perm.side.read(&tap.action) {
        Some((Action::Perm | Action::Question, _, _)) => perm.tap(wire, tap),
        Some((Action::Run | Action::Recover, _, _)) => menu.tap(wire, desk, tap),
        _ => wire.answer(ANSWER_HANDLED),
    }
}

impl Permission {
    /// Handles a tap on a card button. Every tap gets one fixed answer.
    pub fn tap(&self, wire: &dyn Wire, tap: &Tap) {
        let name = self.side.name();
        let Some((action, card, index)) = self.side.read(&tap.action) else { return wire.answer(ANSWERED_LINE) };
        if !matches!(action, Action::Perm | Action::Question) {
            return wire.answer(ANSWERED_LINE);
        }
        let id = i64::try_from(card).unwrap_or(0);
        let row = self.store.row(name, id).unwrap_or(None);
        let on = tap.on.as_ref();
        let plan = row.as_ref().is_some_and(|r| r.kind == "plan");
        match (action, plan) {
            (Action::Question, _) => self.question_tap(wire, (card, index), row, on),
            (_, true) => self.plan_tap(wire, (card, index), row, on),
            _ => self.permission_tap(wire, (card, index), row, on),
        }
    }

    fn permission_tap(
        &self,
        wire: &dyn Wire,
        (card, index): (u64, u32),
        row: Option<InteractionRow>,
        on: Option<&MessageRef>,
    ) {
        let id = i64::try_from(card).unwrap_or(0);
        let Some(allow) = decide(card, index, row.as_ref(), on, (self.env.now_ms)()) else {
            return wire.answer(ANSWERED_LINE);
        };
        let word = if allow { "allow" } else { "deny" };
        match self.store.resolve(id, word, self.side.name().as_str(), (self.env.now_ms)()) {
            Ok(true) => {}
            Ok(false) => return wire.answer(ANSWERED_LINE),
            Err(_) => {
                self.note("the interaction resolve failed");
                return wire.answer(ANSWERED_LINE);
            }
        }
        let line = if allow { ALLOWED_LINE } else { DENIED_LINE };
        wire.clear();
        wire.answer(line);
        if let Some(row) = row {
            wire.say(&row, line);
            if !wire.turn_answered(&row.task_id) {
                self.note("the turn did not leave PERMISSION");
            }
        }
    }
}
