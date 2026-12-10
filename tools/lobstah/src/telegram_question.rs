//! Question cards (SPEC 26): one button per option of a single choice question, and the tap on one.
//!
//! The switch `telegram.permission_cards` and the presence rule are the ones of permission cards. A tap goes
//! through the same order: validate against the stored row without a write, resolve with one conditional update,
//! clear the buttons, then say one fixed line. The label of the option never goes back to the topic or to a log.

use lobstah_core::channel::button::{self, Action};
use lobstah_core::channel::permission::ANSWERED_LINE;
use lobstah_core::channel::question::{answered_line, card_text, note_text};
use lobstah_core::ids::TaskId;
use lobstah_tasks::ChannelSurfaces;
use lobstah_tasks::{ChannelInteractions, InteractionRow, NewInteraction, Opened};
use lobstah_telegram::callback::{self, Callback};
use lobstah_telegram::ids;
use lobstah_telegram::{Button, CallbackFacts, keyboard_json};
use serde_json::json;

use super::{HOOK_SLACK_MS, Notify, now_ms};
use crate::telegram_card::Tap;
use crate::telegram_handler::{Handler, To};
use crate::telegram_rows::{interaction_here, interaction_thread, place};

/// The answer to a tap that won.
const ANSWERED: &str = "Answered.";

/// One button per option, in order. The data is `q:<id>:<index>`. The label is redacted, then cut.
fn keyboard(id: i64, options: &[(String, String)]) -> String {
    let card = u64::try_from(id).unwrap_or(0);
    let buttons: Vec<Button> = options
        .iter()
        .enumerate()
        .map(|(i, (label, _))| Button {
            text: button::label(label),
            callback_data: callback::encode(Action::Question, card, u32::try_from(i).unwrap_or(u32::MAX)),
        })
        .collect();
    keyboard_json(&buttons)
}

impl Notify {
    /// Opens the interaction and queues its card in one write. `None` when the switch is off, the task has no open
    /// topic or a write fails.
    pub(crate) fn open_question(
        &self,
        id: &TaskId,
        session: &str,
        question: &str,
        options: &[(String, String)],
    ) -> Option<Opened> {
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
        let list: Vec<serde_json::Value> = options.iter().map(|(l, d)| json!({"label": l, "description": d})).collect();
        let payload = serde_json::to_string(&list).ok()?;
        let made = self
            .store
            .interaction_open_question(&new, &payload, &card_text(question, options), |card| keyboard(card, options));
        let Ok(interaction) = made else {
            (self.log)(&format!("telegram: a question card could not be queued for task {id}"));
            return None;
        };
        let _ = self.wake.send(());
        let wait_ms = u64::try_from(self.permission_expiry_ms).unwrap_or(0).saturating_add(HOOK_SLACK_MS);
        Some(Opened { id: interaction, wait_ms })
    }

    /// Records a question that Claude draws in the terminal and queues one note, with no buttons.
    pub(crate) fn note_question(&self, id: &TaskId, session: &str, question: &str) {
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
        if self.store.interaction_note_question(&new, &note_text(question)).is_ok() {
            let _ = self.wake.send(());
        } else {
            (self.log)(&format!("telegram: a question note could not be queued for task {id}"));
        }
    }
}

/// The option index a tap asks for, or `None` when nothing changes. It reads no store.
/// The row must be a pending question, not past its expiry, on the card message of the tap, with `count` stored
/// options and an index below `count`.
pub(crate) fn decide(cb: &Callback, row: Option<&InteractionRow>, count: i64, tap: &Tap, now: i64) -> Option<u32> {
    let row = row?;
    let here = cb.action == Action::Question
        && row.kind == "question"
        && row.state == "pending"
        && now < row.expires_at
        && Some(row.id) == i64::try_from(cb.card_id).ok()
        && interaction_here(row, tap);
    (here && i64::from(cb.index) < count).then_some(cb.index)
}

impl Handler {
    /// A tap on a question card from an allowlisted sender.
    pub(crate) fn question_tap(&self, cb: &CallbackFacts, q: &Callback, tap: &Tap) {
        let id = i64::try_from(q.card_id).unwrap_or(0);
        let row = self.store.interaction(&ids::CHANNEL, id).unwrap_or(None);
        let count = self.store.interaction_option_count(id).ok().flatten().unwrap_or(0);
        let Some(index) = decide(q, row.as_ref(), count, tap, now_ms()) else { return self.answer(cb, ANSWERED_LINE) };
        match self.store.interaction_resolve_choice(id, i64::from(index), "telegram", now_ms()) {
            Ok(true) => {}
            Ok(false) => return self.answer(cb, ANSWERED_LINE),
            Err(_) => {
                (self.log)("telegram: the question resolve failed");
                return self.answer(cb, ANSWERED_LINE);
            }
        }
        self.clear_buttons(cb.chat_id, cb.message_id);
        self.answer(cb, ANSWERED);
        if let Some(row) = row {
            if let Some(thread) = interaction_thread(&row) {
                self.say(&To::Thread(thread), &answered_line(index));
            }
            if self.state.tasks().question_answered(&row.task_id).is_err() {
                (self.log)("telegram: the turn did not leave QUESTION");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn only_a_question_callback_on_the_stored_card_decides() {
        let q = row("question");
        assert_eq!(decide(&cb(Action::Question, 2), Some(&q), 3, &tap(), 10), Some(2));
        assert_eq!(decide(&cb(Action::Question, 3), Some(&q), 3, &tap(), 10), None);
        assert_eq!(decide(&cb(Action::Question, 7), Some(&q), 3, &tap(), 10), None);
        assert_eq!(decide(&cb(Action::Question, 0), Some(&q), 3, &tap(), 1000), None);
        assert_eq!(decide(&cb(Action::Question, 0), None, 3, &tap(), 10), None);
        assert_eq!(decide(&cb(Action::Perm, 1), Some(&q), 3, &tap(), 10), None);
        assert_eq!(decide(&cb(Action::Question, 0), Some(&row("permission")), 3, &tap(), 10), None);
        assert_eq!(decide(&Callback { card_id: 5, ..cb(Action::Question, 0) }, Some(&q), 3, &tap(), 10), None);
        for other in [
            Tap { chat_id: 8, ..tap() },
            Tap { thread_id: Some(4), ..tap() },
            Tap { thread_id: None, ..tap() },
            Tap { message_id: 78, ..tap() },
        ] {
            assert_eq!(decide(&cb(Action::Question, 0), Some(&q), 3, &other, 10), None);
        }
        let none = InteractionRow { message: None, ..q.clone() };
        assert_eq!(decide(&cb(Action::Question, 0), Some(&none), 3, &tap(), 10), None);
        for state in ["resolved", "cancelled", "expired"] {
            let done = InteractionRow { state: state.to_owned(), ..q.clone() };
            assert_eq!(decide(&cb(Action::Question, 0), Some(&done), 3, &tap(), 10), None);
        }
    }

    #[test]
    fn a_permission_decision_never_takes_a_question_row() {
        let q = row("question");
        let perm = Callback { action: Action::Perm, card_id: 4, index: 1 };
        assert_eq!(crate::telegram_permission::decide(&perm, Some(&q), &tap(), 10), None);
    }

    #[test]
    fn the_keyboard_has_one_button_per_option_with_no_text_in_the_data() {
        let key = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
        let options = vec![
            ("Yes".to_owned(), "d".to_owned()),
            (key, String::new()),
            (String::new(), String::new()),
            ("é".repeat(100), String::new()),
        ];
        let parsed = lobstah_telegram::parse_keyboard(&keyboard(12, &options)).unwrap();
        let buttons: Vec<(String, String)> =
            parsed.iter().flatten().map(|b| (b.text.clone(), b.callback_data.clone())).collect();
        let data: Vec<&str> = buttons.iter().map(|b| b.1.as_str()).collect();
        assert_eq!(data, ["q:12:0", "q:12:1", "q:12:2", "q:12:3"]);
        assert_eq!(buttons[0].0, "Yes");
        assert!(buttons[1].0.contains("redacted") && !buttons[1].0.contains("abcdefghij"));
        assert_eq!(buttons[2].0, "(empty)");
        assert_eq!(buttons[3].0.chars().count(), 40);
    }
}
