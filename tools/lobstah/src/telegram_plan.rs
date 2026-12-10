//! Plan approval cards (SPEC 27): the card with two buttons, the note, and the tap.
//!
//! The switch `telegram.permission_cards` and the presence rule are the ones of permission cards. A tap goes
//! through the same order: validate against the stored row without a write, resolve with one conditional update
//! bound to the kind `plan`, clear the buttons, then say one fixed line. No plan text or path goes to a log.

use lobstah_core::channel::button::Action;
use lobstah_core::channel::permission::ANSWERED_LINE;
use lobstah_core::channel::plan::{APPROVED_LINE, BUTTONS, CHANGE_LINE, approves, card_text, note_text};
use lobstah_core::ids::TaskId;
use lobstah_tasks::ChannelSurfaces;
use lobstah_tasks::{ChannelInteractions, InteractionRow, NewInteraction, Opened};
use lobstah_telegram::callback::{self, Callback};
use lobstah_telegram::ids;
use lobstah_telegram::{Button, CallbackFacts, keyboard_json};

use super::{HOOK_SLACK_MS, Notify, now_ms};
use crate::telegram_card::Tap;
use crate::telegram_handler::{Handler, To};
use crate::telegram_rows::{interaction_here, interaction_thread, place};

/// The two buttons in order. The data is `p:<id>:<index>` and holds no text.
fn keyboard(id: i64) -> String {
    let card = u64::try_from(id).unwrap_or(0);
    let buttons: Vec<Button> = BUTTONS
        .iter()
        .map(|(text, index)| Button {
            text: (*text).to_owned(),
            callback_data: callback::encode(Action::Perm, card, *index),
        })
        .collect();
    keyboard_json(&buttons)
}

impl Notify {
    /// Opens the interaction and queues its card in one write. `None` when the switch is off, the task has no open
    /// topic or a write fails.
    pub(crate) fn open_plan(&self, id: &TaskId, session: &str, path: &str, plan: &str) -> Option<Opened> {
        if !self.permission_cards {
            return None;
        }
        let (chat_id, thread_id) =
            self.store.surface_thread(&ids::CHANNEL, id.as_str()).ok().flatten().as_ref().and_then(ids::ids_of)?;
        let now_ms = now_ms();
        let expires_at = now_ms.saturating_add(self.permission_expiry_ms);
        let (area, thread) = place(chat_id, thread_id);
        let new = NewInteraction {
            channel: &ids::CHANNEL,
            task_id: id.as_str(),
            session_id: session,
            area: area.as_ref(),
            thread: thread.as_ref(),
            now_ms,
            expires_at,
        };
        let Ok(interaction) = self.store.interaction_open_plan(&new, &card_text(path, plan), keyboard) else {
            (self.log)(&format!("telegram: a plan card could not be queued for task {id}"));
            return None;
        };
        let _ = self.wake.send(());
        let wait_ms = u64::try_from(self.permission_expiry_ms).unwrap_or(0).saturating_add(HOOK_SLACK_MS);
        Some(Opened { id: interaction, wait_ms })
    }

    /// Records a plan that Claude draws in the terminal and queues one note, with no buttons and no id.
    pub(crate) fn note_plan(&self, id: &TaskId, session: &str) {
        if !self.permission_cards {
            return;
        }
        let Some((chat_id, thread_id)) =
            self.store.surface_thread(&ids::CHANNEL, id.as_str()).ok().flatten().as_ref().and_then(ids::ids_of)
        else {
            return;
        };
        let now_ms = now_ms();
        let (area, thread) = place(chat_id, thread_id);
        let new = NewInteraction {
            channel: &ids::CHANNEL,
            task_id: id.as_str(),
            session_id: session,
            area: area.as_ref(),
            thread: thread.as_ref(),
            now_ms,
            expires_at: now_ms,
        };
        if self.store.interaction_note_plan(&new, &note_text()).is_ok() {
            let _ = self.wake.send(());
        } else {
            (self.log)(&format!("telegram: a plan note could not be queued for task {id}"));
        }
    }
}

/// What a tap asks for: `Some(true)` approves, `Some(false)` keeps planning, `None` changes nothing. It reads no
/// store. The row must be a pending plan, not past its expiry, on the card message of the tap, and the index
/// must be one of the two buttons.
pub(crate) fn decide(cb: &Callback, row: Option<&InteractionRow>, tap: &Tap, now: i64) -> Option<bool> {
    let row = row?;
    let here = cb.action == Action::Perm
        && row.kind == "plan"
        && row.state == "pending"
        && now < row.expires_at
        && Some(row.id) == i64::try_from(cb.card_id).ok()
        && interaction_here(row, tap);
    if here { approves(cb.index) } else { None }
}

impl Handler {
    /// A tap on a plan card from an allowlisted sender. The caller found the stored row of kind `plan`.
    pub(crate) fn plan_tap(&self, cb: &CallbackFacts, p: &Callback, tap: &Tap, row: Option<&InteractionRow>) {
        let id = i64::try_from(p.card_id).unwrap_or(0);
        let Some(approve) = decide(p, row, tap, now_ms()) else { return self.answer(cb, ANSWERED_LINE) };
        let word = if approve { "allow" } else { "deny" };
        match self.store.interaction_resolve_plan(id, word, "telegram", now_ms()) {
            Ok(true) => {}
            Ok(false) => return self.answer(cb, ANSWERED_LINE),
            Err(_) => {
                (self.log)("telegram: the plan resolve failed");
                return self.answer(cb, ANSWERED_LINE);
            }
        }
        let line = if approve { APPROVED_LINE } else { CHANGE_LINE };
        self.clear_buttons(cb.chat_id, cb.message_id);
        self.answer(cb, line);
        if let Some(row) = row {
            if let Some(thread) = interaction_thread(row) {
                self.say(&To::Thread(thread), line);
            }
            if self.state.tasks().permission_answered(&row.task_id).is_err() {
                (self.log)("telegram: the turn did not leave PERMISSION");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_core::channel::plan::{APPROVE_INDEX, CHANGE_INDEX};

    fn row(kind: &str) -> InteractionRow {
        InteractionRow {
            id: 4,
            task_id: "t".to_owned(),
            session_id: "s".to_owned(),
            kind: kind.to_owned(),
            state: "pending".to_owned(),
            answer: None,
            area: ids::area_opt(9),
            thread: ids::thread_opt(3),
            message: Some(ids::message(77)),
            cleared: false,
            expires_at: 1000,
        }
    }

    fn cb(action: Action, index: u32) -> Callback {
        Callback { action, card_id: 4, index }
    }

    fn tap() -> Tap {
        Tap { chat_id: 9, thread_id: Some(3), message_id: 77 }
    }

    #[test]
    fn only_a_perm_callback_on_the_stored_plan_card_decides() {
        let r = row("plan");
        assert_eq!(decide(&cb(Action::Perm, APPROVE_INDEX), Some(&r), &tap(), 10), Some(true));
        assert_eq!(decide(&cb(Action::Perm, CHANGE_INDEX), Some(&r), &tap(), 10), Some(false));
        assert_eq!(decide(&cb(Action::Perm, 2), Some(&r), &tap(), 10), None);
        assert_eq!(decide(&cb(Action::Perm, 0), Some(&r), &tap(), 1000), None);
        assert_eq!(decide(&cb(Action::Perm, 0), None, &tap(), 10), None);
        assert_eq!(decide(&cb(Action::Question, 0), Some(&r), &tap(), 10), None);
        assert_eq!(decide(&Callback { card_id: 5, ..cb(Action::Perm, 0) }, Some(&r), &tap(), 10), None);
        for other in [
            Tap { chat_id: 8, ..tap() },
            Tap { thread_id: Some(4), ..tap() },
            Tap { thread_id: None, ..tap() },
            Tap { message_id: 78, ..tap() },
        ] {
            assert_eq!(decide(&cb(Action::Perm, 0), Some(&r), &other, 10), None);
        }
        let none = InteractionRow { message: None, ..r.clone() };
        assert_eq!(decide(&cb(Action::Perm, 0), Some(&none), &tap(), 10), None);
        for state in ["resolved", "cancelled", "expired"] {
            let done = InteractionRow { state: state.to_owned(), ..r.clone() };
            assert_eq!(decide(&cb(Action::Perm, 0), Some(&done), &tap(), 10), None);
        }
    }

    #[test]
    fn a_plan_tap_never_takes_another_kind_and_the_reverse() {
        for kind in ["permission", "question"] {
            assert_eq!(decide(&cb(Action::Perm, 0), Some(&row(kind)), &tap(), 10), None, "{kind}");
        }
        let plan = row("plan");
        assert_eq!(crate::telegram_permission::decide(&cb(Action::Perm, 1), Some(&plan), &tap(), 10), None);
        assert_eq!(crate::telegram_permission::decide(&cb(Action::Perm, 0), Some(&plan), &tap(), 10), None);
        assert_eq!(
            crate::telegram_permission::question::decide(&cb(Action::Question, 0), Some(&plan), 3, &tap(), 10),
            None
        );
    }

    #[test]
    fn the_keyboard_has_the_two_buttons_in_order_with_no_text_in_the_data() {
        let parsed = lobstah_telegram::parse_keyboard(&keyboard(12)).unwrap();
        let buttons: Vec<(&str, &str)> =
            parsed.iter().flatten().map(|b| (b.text.as_str(), b.callback_data.as_str())).collect();
        assert_eq!(buttons, [("Approve plan", "p:12:0"), ("Tell Claude what to change", "p:12:1")]);
        assert_eq!(decide(&cb(Action::Perm, 0), Some(&row("plan")), &tap(), 10), Some(true));
        assert_eq!(decide(&cb(Action::Perm, 1), Some(&row("plan")), &tap(), 10), Some(false));
    }
}
