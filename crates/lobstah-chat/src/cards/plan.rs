//! The plan approval card (SPEC 27): the card with two buttons, the note, and the tap.
//!
//! The switch and the presence rule are the ones of permission cards. A tap resolves with one conditional update
//! bound to the kind `plan`. No plan text or path goes to a log.

use lobstah_core::channel::button::Action;
use lobstah_core::channel::permission::ANSWERED_LINE;
use lobstah_core::channel::plan::{APPROVED_LINE, BUTTONS, CHANGE_LINE, approves, card_text, note_text};
use lobstah_core::channel::surface::MessageRef;
use lobstah_core::ids::TaskId;
use lobstah_tasks::{InteractionRow, Opened};

use super::tap::{Wire, here};
use super::{Permission, Side};

/// The two buttons in order. The id of each holds no text. Empty when the channel cannot make an id.
#[must_use]
pub fn keyboard(side: &dyn Side, id: i64) -> String {
    let card = u64::try_from(id).unwrap_or(0);
    let ids: Option<Vec<_>> = BUTTONS.iter().map(|(_, index)| side.action(Action::Perm, card, *index)).collect();
    let Some(ids) = ids else { return String::new() };
    let buttons: Vec<_> = BUTTONS.iter().map(|(text, _)| *text).zip(&ids).collect();
    side.keyboard(&buttons)
}

/// What a tap asks for: `Some(true)` approves, `Some(false)` keeps planning, `None` changes nothing. It reads no
/// store. The row must be a pending plan, not past its expiry, on the card message of the tap, and the index
/// must be one of the two buttons.
#[must_use]
pub fn decide_plan(
    card_id: u64,
    index: u32,
    row: Option<&InteractionRow>,
    on: Option<&MessageRef>,
    now: i64,
) -> Option<bool> {
    let row = row?;
    let ok = row.kind == "plan"
        && row.state == "pending"
        && now < row.expires_at
        && Some(row.id) == i64::try_from(card_id).ok()
        && here(row, on);
    if ok { approves(index) } else { None }
}

impl Permission {
    /// Opens the interaction and queues its card in one write. `None` when the switch is off, the task has no place
    /// or a write fails.
    pub(super) fn open_plan(&self, id: &TaskId, session: &str, path: &str, plan: &str) -> Option<Opened> {
        if !self.cfg.enabled {
            return None;
        }
        let made = self.with_new(id, session, self.cfg.expiry_ms, |new| {
            self.store.open_plan(new, &card_text(path, plan), Box::new(|n| keyboard(&*self.side, n)))
        })?;
        let Ok(interaction) = made else {
            self.note(&format!("a plan card could not be queued for task {id}"));
            return None;
        };
        (self.env.wake)();
        Some(Opened { id: interaction, wait_ms: self.wait_ms() })
    }

    /// Records a plan that Claude draws in the terminal and queues one note, with no buttons and no id.
    pub(super) fn note_plan(&self, id: &TaskId, session: &str) {
        if !self.cfg.enabled {
            return;
        }
        let Some(made) = self.with_new(id, session, 0, |new| self.store.note_plan(new, &note_text())) else { return };
        if made.is_ok() {
            (self.env.wake)();
        } else {
            self.note(&format!("a plan note could not be queued for task {id}"));
        }
    }

    pub(super) fn plan_tap(
        &self,
        wire: &dyn Wire,
        (card, index): (u64, u32),
        row: Option<InteractionRow>,
        on: Option<&MessageRef>,
    ) {
        let id = i64::try_from(card).unwrap_or(0);
        let Some(approve) = decide_plan(card, index, row.as_ref(), on, (self.env.now_ms)()) else {
            return wire.answer(ANSWERED_LINE);
        };
        let word = if approve { "allow" } else { "deny" };
        match self.store.resolve_plan(id, word, self.side.name().as_str(), (self.env.now_ms)()) {
            Ok(true) => {}
            Ok(false) => return wire.answer(ANSWERED_LINE),
            Err(_) => {
                self.note("the plan resolve failed");
                return wire.answer(ANSWERED_LINE);
            }
        }
        let line = if approve { APPROVED_LINE } else { CHANGE_LINE };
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
