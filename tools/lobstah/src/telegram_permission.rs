//! Permission cards (TELEGRAM_PLAN slice T7a, SPEC 27): the card, the outcome the waiting hook reads, and the tap.
//!
//! Order of a tap: parse, validate against the stored row without a write, resolve with one conditional update,
//! clear the buttons, then say one fixed line. A tap that loses is answered "Already answered." and changes nothing.
//! The decision reaches Claude only through the waiting hook. No summary, command or path goes to a log.

use lobstah_core::channel::button::Action;
use lobstah_core::channel::permission::{ALLOWED_LINE, ANSWERED_LINE, DENIED_LINE, card_text, note_text};
use lobstah_core::ids::TaskId;
use lobstah_tasks::{ChannelInteractionEnds, ChannelInteractions, ChannelSurfaces};
use lobstah_tasks::{InteractionRow, NewInteraction, Opened, Outcome};
use lobstah_telegram::callback::{self, Callback};
use lobstah_telegram::ids;
use lobstah_telegram::{Button, CallbackFacts, keyboard_json};

use crate::telegram_card::Tap;
use crate::telegram_handler::{Handler, To};
use crate::telegram_outbox::{Notify, now_ms};
use crate::telegram_rows::{interaction_here, interaction_thread, place};

#[path = "telegram_plan.rs"]
pub(crate) mod plan;
#[path = "telegram_question.rs"]
pub(crate) mod question;

/// Test-only override of the expiry. A loopback Telegram base honors it, the production base does not.
pub const EXPIRY_ENV: &str = "LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS";
/// The expiry of a permission card: ten minutes. SPEC 26 names no value, so this is a fixed choice.
pub const EXPIRY_DEFAULT_MS: i64 = 600_000;
/// Extra time the hook waits after the expiry, so it sees the expired state.
const HOOK_SLACK_MS: u64 = 15_000;

/// The expiry in milliseconds. The override applies only to a loopback base and only for a positive number.
#[must_use]
pub fn expiry_ms(value: Option<&str>, loopback: bool) -> i64 {
    let given = value.and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0);
    given.filter(|_| loopback).unwrap_or(EXPIRY_DEFAULT_MS)
}

/// The callback index of the `Allow once` button. `decide` and `keyboard` both use it.
const ALLOW_INDEX: u32 = 1;
/// The callback index of the `Deny` button.
const DENY_INDEX: u32 = 0;

/// The two buttons, in order: `Allow once` then `Deny`.
fn keyboard(id: i64) -> String {
    let data = |index| callback::encode(Action::Perm, u64::try_from(id).unwrap_or(0), index);
    keyboard_json(&[
        Button { text: "Allow once".to_owned(), callback_data: data(ALLOW_INDEX) },
        Button { text: "Deny".to_owned(), callback_data: data(DENY_INDEX) },
    ])
}

impl Notify {
    /// Opens the interaction and queues its card in one write. `None` when the task has no open topic or a write fails.
    pub(crate) fn open_permission(&self, id: &TaskId, session: &str, tool: &str, detail: &str) -> Option<Opened> {
        if !self.permission_cards {
            return None;
        }
        let (chat_id, thread_id) =
            self.store.surface_thread(&ids::CHANNEL, id.as_str()).ok().flatten().as_ref().and_then(ids::ids_of)?;
        let now_ms = now_ms();
        let expires_at = now_ms.saturating_add(self.permission_expiry_ms);
        let (area, thread) = place(chat_id, thread_id);
        let (channel, task_id) = (&ids::CHANNEL, id.as_str());
        let new = NewInteraction {
            channel,
            task_id,
            session_id: session,
            area: area.as_ref(),
            thread: thread.as_ref(),
            now_ms,
            expires_at,
        };
        let made = self.store.interaction_open_permission(&new, &card_text(tool, detail), keyboard);
        let Ok(interaction) = made else {
            (self.log)(&format!("telegram: a permission card could not be queued for task {id}"));
            return None;
        };
        let _ = self.wake.send(());
        let wait_ms = u64::try_from(self.permission_expiry_ms).unwrap_or(0).saturating_add(HOOK_SLACK_MS);
        Some(Opened { id: interaction, wait_ms })
    }

    /// The presence window. Zero while the switch is off, so the daemon starts no tmux query.
    pub(crate) const fn presence_window(&self) -> i64 {
        if self.permission_cards { self.presence_window_s } else { 0 }
    }

    /// Records a request that Claude draws in the terminal and queues one note, with no buttons.
    /// The same gates as the card apply. A store failure logs the task id only.
    pub(crate) fn note_permission(&self, id: &TaskId, session: &str, tool: &str, detail: &str) {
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
        if self.store.interaction_note_permission(&new, &note_text(tool, detail)).is_ok() {
            let _ = self.wake.send(());
        } else {
            (self.log)(&format!("telegram: a permission note could not be queued for task {id}"));
        }
    }

    /// The task, session and creation time (ms) of a pending card.
    pub(crate) fn pending_card_of(&self, id: i64) -> Option<(TaskId, String, i64)> {
        let (task, session, created) = self.store.interaction_pending_card(&ids::CHANNEL, id).ok().flatten()?;
        Some((TaskId::parse(&task).ok()?, session, created))
    }

    /// Hands a pending card over. A store failure counts as not handed over.
    pub(crate) fn hand_over_row(&self, id: i64, now_ms: i64) -> bool {
        self.store.interaction_hand_over(id, now_ms).unwrap_or(false)
    }

    /// Where the interaction stands. A pending row past its expiry becomes expired first.
    pub(crate) fn outcome_of(&self, id: i64) -> Outcome {
        if self.store.interaction_expire_due(&ids::CHANNEL, now_ms()).is_err() {
            return Outcome::NoDecision;
        }
        match self.store.interaction(&ids::CHANNEL, id) {
            Ok(Some(row)) if row.kind == "question" => match row.state.as_str() {
                "pending" => Outcome::Pending,
                "resolved" => match self.store.interaction_choice(id) {
                    Ok(Some(index)) => u32::try_from(index).map_or(Outcome::NoDecision, Outcome::Choice),
                    _ => Outcome::NoDecision,
                },
                _ => Outcome::NoDecision,
            },
            Ok(Some(row)) if row.kind == "plan" => match (row.state.as_str(), row.answer.as_deref()) {
                ("pending", _) => Outcome::Pending,
                ("resolved", Some("allow")) => Outcome::Allow,
                ("resolved", Some("deny")) => Outcome::Deny,
                _ => Outcome::NoDecision,
            },
            Ok(Some(row)) if row.kind == "permission" => match (row.state.as_str(), row.answer.as_deref()) {
                ("pending", _) => Outcome::Pending,
                ("resolved", Some("allow")) => Outcome::Allow,
                ("resolved", Some("deny")) => Outcome::Deny,
                _ => Outcome::NoDecision,
            },
            _ => Outcome::NoDecision,
        }
    }
}

/// The answer a tap asks for: `Some(true)` allows, `Some(false)` denies, `None` changes nothing.
/// It reads no store. The row must be a pending permission, not past its expiry, on the card message of the tap.
pub(crate) fn decide(cb: &Callback, row: Option<&InteractionRow>, tap: &Tap, now: i64) -> Option<bool> {
    let row = row?;
    let here = row.kind == "permission"
        && row.state == "pending"
        && now < row.expires_at
        && Some(row.id) == i64::try_from(cb.card_id).ok()
        && interaction_here(row, tap);
    match cb.index {
        ALLOW_INDEX if here => Some(true),
        DENY_INDEX if here => Some(false),
        _ => None,
    }
}

impl Handler {
    /// A tap on a permission card from an allowlisted sender.
    pub(crate) fn permission_tap(&self, cb: &CallbackFacts, perm: &Callback, tap: &Tap) {
        let id = i64::try_from(perm.card_id).unwrap_or(0);
        let row = self.store.interaction(&ids::CHANNEL, id).unwrap_or(None);
        if row.as_ref().is_some_and(|r| r.kind == "plan") {
            return self.plan_tap(cb, perm, tap, row.as_ref());
        }
        let Some(allow) = decide(perm, row.as_ref(), tap, now_ms()) else { return self.answer(cb, ANSWERED_LINE) };
        let word = if allow { "allow" } else { "deny" };
        match self.store.interaction_resolve(id, word, "telegram", now_ms()) {
            Ok(true) => {}
            Ok(false) => return self.answer(cb, ANSWERED_LINE),
            Err(_) => {
                (self.log)("telegram: the interaction resolve failed");
                return self.answer(cb, ANSWERED_LINE);
            }
        }
        let line = if allow { ALLOWED_LINE } else { DENIED_LINE };
        self.clear_buttons(cb.chat_id, cb.message_id);
        self.answer(cb, line);
        if let Some(row) = row {
            if let Some(thread) = interaction_thread(&row) {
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

    fn row() -> InteractionRow {
        InteractionRow {
            id: 4,
            task_id: "t".to_owned(),
            session_id: "s".to_owned(),
            kind: "permission".to_owned(),
            state: "pending".to_owned(),
            answer: None,
            area: ids::area_opt(9),
            thread: ids::thread_opt(3),
            message: Some(ids::message(77)),
            cleared: false,
            expires_at: 1000,
        }
    }

    fn cb(index: u32) -> Callback {
        Callback { action: Action::Perm, card_id: 4, index }
    }

    fn tap() -> Tap {
        Tap { chat_id: 9, thread_id: Some(3), message_id: 77 }
    }

    #[test]
    fn a_tap_on_the_stored_message_decides_and_anything_else_does_not() {
        assert_eq!(decide(&cb(1), Some(&row()), &tap(), 10), Some(true));
        assert_eq!(decide(&cb(0), Some(&row()), &tap(), 10), Some(false));
        assert_eq!(decide(&cb(2), Some(&row()), &tap(), 10), None);
        assert_eq!(decide(&cb(1), None, &tap(), 10), None);
        assert_eq!(decide(&cb(1), Some(&row()), &tap(), 1000), None);
        assert_eq!(decide(&Callback { card_id: 5, ..cb(1) }, Some(&row()), &tap(), 10), None);
        for other in [
            Tap { chat_id: 8, ..tap() },
            Tap { thread_id: Some(4), ..tap() },
            Tap { thread_id: None, ..tap() },
            Tap { message_id: 78, ..tap() },
        ] {
            assert_eq!(decide(&cb(1), Some(&row()), &other, 10), None);
        }
        for state in ["resolved", "cancelled", "expired"] {
            assert_eq!(decide(&cb(1), Some(&InteractionRow { state: state.to_owned(), ..row() }), &tap(), 10), None);
        }
    }

    #[test]
    fn the_keyboard_has_two_buttons_and_the_override_needs_a_loopback_base() {
        let text = keyboard(12);
        assert!(text.contains("Allow once") && text.contains("Deny"));
        assert!(text.contains("p:12:1") && text.contains("p:12:0"));
        let parsed = lobstah_telegram::parse_keyboard(&text).unwrap();
        let buttons: Vec<(&str, &str)> =
            parsed.iter().flatten().map(|b| (b.text.as_str(), b.callback_data.as_str())).collect();
        assert_eq!(buttons, [("Allow once", "p:12:1"), ("Deny", "p:12:0")]);
        assert_eq!(decide(&cb(ALLOW_INDEX), Some(&row()), &tap(), 10), Some(true));
        assert_eq!(decide(&cb(DENY_INDEX), Some(&row()), &tap(), 10), Some(false));
        assert_eq!(expiry_ms(Some("500"), true), 500);
        assert_eq!(expiry_ms(Some("500"), false), EXPIRY_DEFAULT_MS);
        assert_eq!(expiry_ms(Some("0"), true), EXPIRY_DEFAULT_MS);
        assert_eq!(expiry_ms(None, true), EXPIRY_DEFAULT_MS);
    }
}
