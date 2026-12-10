//! The reopen card (SPEC 30): a text for a done or archived task asks first, and the tap decides.
//!
//! One open reopen card per task: a newer text cancels the older card, so one tap never sends two texts.
//! The text sits in the card payload, local only. It is never logged, never in callback data, never sent back.
//! A tap is parsed, checked with no write, taken atomically, its buttons cleared, and only then acted on.

use lobstah_core::channel::button::Action;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, Sent};
use lobstah_telegram::callback;
use lobstah_telegram::{Button, CallbackFacts, keyboard_json};

use crate::telegram_card::{ANSWER_HANDLED, Tap};
use crate::telegram_handler::{Handler, SEND_FAILED, To};
use crate::telegram_outbox::now_ms;
use crate::telegram_rows::{card_here, card_shown, card_thread, tapped};
use lobstah_tasks::{CardRow, ChannelCards};
use lobstah_telegram::ids;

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
pub(crate) const REOPEN: &str = "reopen";
/// The button index of `Reopen & Continue`.
pub(crate) const REOPEN_INDEX: u32 = 0;
/// The button index of `Cancel`.
pub(crate) const CANCEL_INDEX: u32 = 1;

#[cfg(test)]
pub(crate) const ALL: [&str; 10] = [
    DONE_LINE,
    ARCHIVED_LINE,
    REOPEN_LABEL,
    CANCEL_LABEL,
    ANSWER_REOPENED,
    ANSWER_CANCELLED,
    REOPEN_FAILED,
    ANSWER_FULL,
    ANSWER_NOT_QUEUED,
    ANSWER_NOT_STARTED,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReopenDecision {
    /// Nothing changes. The tap is answered "Already handled".
    Handled,
    /// Take this card, reopen the task and send the stored text.
    Reopen { card_id: i64 },
    /// Take this card and send nothing.
    Cancel { card_id: i64 },
}

/// The two buttons of a reopen card.
pub(crate) fn buttons(card_id: i64) -> Vec<Button> {
    let id = u64::try_from(card_id).unwrap_or(0);
    vec![
        Button { text: REOPEN_LABEL.to_owned(), callback_data: callback::encode(Action::Run, id, REOPEN_INDEX) },
        Button { text: CANCEL_LABEL.to_owned(), callback_data: callback::encode(Action::Run, id, CANCEL_INDEX) },
    ]
}

/// The decision for one tap: the data, the card as stored, and where the tap happened. It reads no store.
pub(crate) fn decide_reopen(data: Option<&str>, card: Option<&CardRow>, tap: &Tap) -> ReopenDecision {
    let Some(cb) = data.and_then(callback::parse) else { return ReopenDecision::Handled };
    let (Some(card), Ok(card_id)) = (card, i64::try_from(cb.card_id)) else { return ReopenDecision::Handled };
    let here = cb.action == Action::Run
        && card.id == card_id
        && card.kind == REOPEN
        && card.state == "open"
        && card_here(card, tap);
    match (here, cb.index) {
        (true, REOPEN_INDEX) => ReopenDecision::Reopen { card_id },
        (true, CANCEL_INDEX) => ReopenDecision::Cancel { card_id },
        _ => ReopenDecision::Handled,
    }
}

impl Handler {
    /// A text for a done or archived task: one card with the text kept locally and two buttons.
    pub(crate) fn reopen_card(&self, selector: &str, text: &str, to: &To<'_>) {
        let To::Thread(thread) = *to else { return self.say(to, SEND_FAILED) };
        let Ok(task) = self.state.tasks().get_task(selector) else { return self.say(to, SEND_FAILED) };
        let line = if task.lifecycle == Lifecycle::Archived { ARCHIVED_LINE } else { DONE_LINE };
        let now = now_ms();
        let made = self.store.card_cancel_open(&ids::CHANNEL, task.id.as_str(), REOPEN).and_then(|old| {
            for card in old {
                if let Some((chat, message)) = card_shown(&card) {
                    self.clear_buttons(chat, message);
                }
            }
            self.store.card_create(task.id.as_str(), REOPEN, &ids::surface(self.chat_id, thread), text, now)
        });
        let Ok(card_id) = made else { return self.say(to, SEND_FAILED) };
        if !self.notify.card(thread, line, &keyboard_json(&buttons(card_id)), card_id) {
            (self.log)("telegram: a card could not be queued");
        }
    }

    /// A tap on a reopen card, after the allowlist. The caller found the card.
    pub(crate) fn reopen_tap(&self, cb: &CallbackFacts, card: &CardRow, tap: &Tap) {
        let (card_id, reopen) = match decide_reopen(cb.data.as_deref(), Some(card), tap) {
            ReopenDecision::Handled => return self.answer(cb, ANSWER_HANDLED),
            ReopenDecision::Reopen { card_id } => (card_id, true),
            ReopenDecision::Cancel { card_id } => (card_id, false),
        };
        let taken = self.store.card_take(card_id, &tapped(cb.chat_id, &card.surface.thread, cb.message_id));
        let row = match taken {
            Ok(Some(row)) => row,
            Ok(None) => return self.answer(cb, ANSWER_HANDLED),
            Err(_) => {
                (self.log)("telegram: the card take failed");
                return self.answer(cb, ANSWER_CANCELLED);
            }
        };
        self.clear_buttons(cb.chat_id, cb.message_id);
        if !reopen {
            return self.answer(cb, ANSWER_CANCELLED);
        }
        let done = self.state.tasks().reopen_with_input(&row.task_id, &row.payload, "telegram");
        let (answer, said) = reopen_reply(&done);
        self.answer(cb, answer);
        if let Some(line) = said
            && let Some(thread) = card_thread(&row)
        {
            self.say(&To::Thread(thread), line);
        }
    }
}

/// The toast and the optional topic line for the result of a reopen. It reads no store.
pub(crate) fn reopen_reply(done: &Result<Option<Sent>, AppError>) -> (&'static str, Option<&'static str>) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_core::input::Route;

    fn card(state: &str) -> CardRow {
        CardRow {
            id: 4,
            task_id: "t".into(),
            kind: REOPEN.into(),
            surface: ids::surface(5, 7),
            message: Some(ids::message(90)),
            payload: "hello".into(),
            state: state.into(),
            created_at: 1,
        }
    }

    const TAP: Tap = Tap { chat_id: 5, thread_id: Some(7), message_id: 90 };

    #[test]
    fn button_zero_reopens_and_button_one_cancels() {
        let b = buttons(4);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].text.as_str(), b[0].callback_data.as_str()), ("Reopen & Continue", "r:4:0"));
        assert_eq!((b[1].text.as_str(), b[1].callback_data.as_str()), ("Cancel", "r:4:1"));
        for (button, want) in b.iter().zip([REOPEN_INDEX, CANCEL_INDEX]) {
            assert_eq!(callback::parse(&button.callback_data).map(|c| c.index), Some(want));
        }
        assert_eq!(
            decide_reopen(Some(&b[0].callback_data), Some(&card("open")), &TAP),
            ReopenDecision::Reopen { card_id: 4 }
        );
        assert_eq!(
            decide_reopen(Some(&b[1].callback_data), Some(&card("open")), &TAP),
            ReopenDecision::Cancel { card_id: 4 }
        );
    }

    #[test]
    fn every_other_tap_is_handled() {
        let open = card("open");
        let wrong = [
            (Some("r:4:2"), Some(&open), TAP),
            (Some("r:5:0"), Some(&open), TAP),
            (Some("p:4:0"), Some(&open), TAP),
            (Some("junk"), Some(&open), TAP),
            (None, Some(&open), TAP),
            (Some("r:4:0"), None, TAP),
            (Some("r:4:0"), Some(&open), Tap { chat_id: 6, ..TAP }),
            (Some("r:4:0"), Some(&open), Tap { thread_id: Some(8), ..TAP }),
            (Some("r:4:0"), Some(&open), Tap { thread_id: None, ..TAP }),
            (Some("r:4:0"), Some(&open), Tap { message_id: 91, ..TAP }),
        ];
        for (data, c, tap) in wrong {
            assert_eq!(decide_reopen(data, c, &tap), ReopenDecision::Handled, "{data:?} {tap:?}");
        }
        for state in ["used", "cancelled"] {
            assert_eq!(decide_reopen(Some("r:4:0"), Some(&card(state)), &TAP), ReopenDecision::Handled);
        }
        let unsent = CardRow { message: None, ..open.clone() };
        assert_eq!(decide_reopen(Some("r:4:0"), Some(&unsent), &TAP), ReopenDecision::Handled);
        let run = CardRow { kind: "run".into(), ..open };
        assert_eq!(decide_reopen(Some("r:4:0"), Some(&run), &TAP), ReopenDecision::Handled);
    }

    #[test]
    fn each_outcome_has_one_true_line() {
        let ok = |s| reopen_reply(&Ok(Some(s)));
        assert_eq!(ok(Sent::Queued { pending: 1 }), (ANSWER_REOPENED, None));
        assert_eq!(ok(Sent::QueuedWithError { pending: 1 }), (ANSWER_NOT_STARTED, Some(ANSWER_NOT_STARTED)));
        assert_eq!(ok(Sent::Lost), (ANSWER_NOT_QUEUED, Some(ANSWER_NOT_QUEUED)));
        assert_eq!(ok(Sent::Refused(Route::Queue)), (ANSWER_FULL, Some(ANSWER_FULL)));
        assert_eq!(reopen_reply(&Ok(None)), (ANSWER_HANDLED, None));
        assert_eq!(reopen_reply(&Err(AppError::NotFound)), (ANSWER_HANDLED, None));
        assert_eq!(reopen_reply(&Err(AppError::Storage)), (ANSWER_CANCELLED, Some(REOPEN_FAILED)));
    }

    #[test]
    fn the_fixed_lines_are_plain_and_short() {
        for line in ALL {
            assert!(
                !line.contains('\u{2014}') && line.split('.').all(|s| s.split_whitespace().count() <= 20),
                "{line}"
            );
        }
    }
}
