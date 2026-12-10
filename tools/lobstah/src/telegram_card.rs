//! Inline-button cards for the `/run` menu (TELEGRAM_PLAN slice T6) and the taps on them.
//!
//! Order of a tap: parse, check the card against the tap, take the card (open to used), clear the buttons, then run.
//! The answer and the button clearing are direct client calls from the poll thread, never under the task guard.
//! A failure of either is logged with ids only and does not stop the action: the card is already used, so a second
//! tap cannot run the command twice. The command is read from the stored payload at tap time, never from the tap.

use lobstah_core::channel::button::{Action, label};
use lobstah_tasks::{AppError, CardRow, ChannelCards, RunSource};
use lobstah_telegram::callback;
use lobstah_telegram::ids;
use lobstah_telegram::{BotClient, BotTransport, Button, CallbackFacts, keyboard_json};

use crate::telegram_command::FAILED;
use crate::telegram_handler::{Handler, To};
use crate::telegram_rows::{card_here, card_shown, card_thread, tapped};

pub const NO_RECENT: &str = "No recent command to run.";
pub const TAP_LINE: &str = "Tap a command to run it.";
pub const ANSWER_RUNNING: &str = "Running.";
pub const ANSWER_HANDLED: &str = "Already handled";
pub const ANSWER_NOT_RUN: &str = "Not run.";
pub const RUN_WORKING: &str = "Claude is working. Send /esc first. Nothing was run.";
pub const RUN_WAITING: &str = "Claude waits for an answer in the terminal. Nothing was run.";
pub const RUN_NOT_LIVE: &str = "Claude is not running for this task. Nothing was run.";
pub const RUN_STALE: &str = "That command is no longer offered. Nothing was run.";
pub const RUN_NOT_OPEN: &str = "This task is not open. Nothing was run.";
pub const RUN_FAILED: &str = "Lobstah could not run that. Nothing was run.";

/// The kind name of a run card.
const RUN: &str = "run";
/// Most commands one run card offers.
pub const MENU_MAX: usize = 3;

/// Every fixed line, for the tests.
#[cfg(test)]
pub(crate) const ALL: [&str; 11] = [
    NO_RECENT,
    TAP_LINE,
    ANSWER_RUNNING,
    ANSWER_HANDLED,
    ANSWER_NOT_RUN,
    RUN_WORKING,
    RUN_WAITING,
    RUN_NOT_LIVE,
    RUN_STALE,
    RUN_NOT_OPEN,
    RUN_FAILED,
];

/// The two direct client calls a card needs. A fake stands in for the network in tests.
pub trait CardWire: Send + Sync {
    /// Answers the callback query. Returns false on a failure.
    fn answer(&self, query_id: &str, text: &str) -> bool;
    /// Removes the buttons of one message. Returns false on a failure.
    fn clear(&self, chat_id: i64, message_id: i64) -> bool;
}

impl<T: BotTransport + Send + Sync> CardWire for BotClient<T> {
    fn answer(&self, query_id: &str, text: &str) -> bool {
        self.answer_callback_query(query_id, text).is_ok()
    }

    fn clear(&self, chat_id: i64, message_id: i64) -> bool {
        self.clear_buttons(chat_id, message_id).is_ok()
    }
}

/// Where a tap happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tap {
    pub chat_id: i64,
    pub thread_id: Option<i64>,
    pub message_id: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// Nothing changes. The tap is answered "Already handled".
    Handled,
    /// Take this card and run the command at this index.
    Run { card_id: i64, index: usize },
}

/// The commands of a run card payload.
pub(crate) fn commands_of(payload: &str) -> Vec<String> {
    serde_json::from_str(payload).unwrap_or_default()
}

/// The decision for one tap: the data, the card as stored, and where the tap happened. It reads no store.
pub(crate) fn decide(data: Option<&str>, card: Option<&CardRow>, tap: &Tap) -> Decision {
    let Some(cb) = data.and_then(callback::parse) else { return Decision::Handled };
    if cb.action != Action::Run {
        return Decision::Handled;
    }
    let (Some(card), Ok(card_id)) = (card, i64::try_from(cb.card_id)) else { return Decision::Handled };
    let here = card.id == card_id && card.kind == RUN && card.state == "open" && card_here(card, tap);
    let index = usize::try_from(cb.index).unwrap_or(usize::MAX);
    if here && index < commands_of(&card.payload).len() { Decision::Run { card_id, index } } else { Decision::Handled }
}

/// The topic line for a refused run. The use case error text never holds the command.
pub(crate) fn run_refusal(e: &AppError) -> &'static str {
    match e {
        AppError::TaskDone => RUN_NOT_OPEN,
        AppError::InvalidInput(m) if m.contains("working") => RUN_WORKING,
        AppError::InvalidInput(m) if m.contains("waits for an answer") => RUN_WAITING,
        AppError::InvalidInput(m) if m.contains("no live") => RUN_NOT_LIVE,
        AppError::InvalidInput(m) if m.contains("no longer offered") => RUN_STALE,
        _ => RUN_FAILED,
    }
}

impl Handler {
    pub(crate) fn answer(&self, cb: &CallbackFacts, text: &str) {
        if !self.wire.answer(&cb.query_id, text) {
            (self.log)(&format!("telegram: callback answer failed, chat {} message {}", cb.chat_id, cb.message_id));
        }
    }

    pub(crate) fn clear_buttons(&self, chat_id: i64, message_id: i64) {
        if !self.wire.clear(chat_id, message_id) {
            (self.log)(&format!("telegram: buttons not cleared, chat {chat_id} message {message_id}"));
        }
    }

    /// A tap from an allowlisted sender. Every tap is answered with a fixed text.
    pub(crate) fn callback(&self, cb: &CallbackFacts) {
        let tap = Tap { chat_id: cb.chat_id, thread_id: cb.thread_id, message_id: cb.message_id };
        if let Some(perm) = cb.data.as_deref().and_then(callback::parse).filter(|c| c.action == Action::Perm) {
            return self.permission_tap(cb, &perm, &tap);
        }
        if let Some(q) = cb.data.as_deref().and_then(callback::parse).filter(|c| c.action == Action::Question) {
            return self.question_tap(cb, &q, &tap);
        }
        let id = cb.data.as_deref().and_then(callback::parse).and_then(|c| i64::try_from(c.card_id).ok());
        let card = match id.map(|id| self.store.card(&ids::CHANNEL, id)) {
            Some(Err(_)) => {
                (self.log)("telegram: the card lookup failed");
                return self.answer(cb, ANSWER_NOT_RUN);
            }
            Some(Ok(card)) => card,
            None => None,
        };
        if let Some(reopen) = card.as_ref().filter(|c| c.kind == crate::telegram_reopen::REOPEN) {
            return self.reopen_tap(cb, reopen, &tap);
        }
        if let Some(recover) = card.as_ref().filter(|c| {
            c.kind == crate::telegram_recover::RECOVER && c.payload == crate::telegram_recover::RECOVER_PAYLOAD
        }) {
            return self.recover_tap(cb, recover, &tap);
        }
        let Decision::Run { card_id, index } = decide(cb.data.as_deref(), card.as_ref(), &tap) else {
            return self.answer(cb, ANSWER_HANDLED);
        };
        let thread = card.as_ref().map_or_else(|| ids::thread(0), |c| c.surface.thread.clone());
        let taken = self.store.card_take(card_id, &tapped(cb.chat_id, &thread, cb.message_id));
        let row = match taken {
            Ok(Some(row)) => row,
            Ok(None) => return self.answer(cb, ANSWER_HANDLED),
            Err(_) => {
                (self.log)("telegram: the card take failed");
                return self.answer(cb, ANSWER_NOT_RUN);
            }
        };
        self.clear_buttons(cb.chat_id, cb.message_id);
        let Some(command) = commands_of(&row.payload).into_iter().nth(index) else {
            return self.answer(cb, ANSWER_HANDLED);
        };
        match self.state.tasks().run_command(&row.task_id, &command, RunSource::Offer) {
            Ok(_) => self.answer(cb, ANSWER_RUNNING),
            Err(e) => {
                self.answer(cb, ANSWER_NOT_RUN);
                if let Some(thread) = card_thread(&row) {
                    self.say(&To::Thread(thread), run_refusal(&e));
                }
            }
        }
    }

    /// `/run` with no argument: offers up to three recent commands of the task as buttons.
    pub(crate) fn run_menu(&self, to: &To<'_>, thread: i64, task_id: &str) {
        let commands = match self.state.tasks().task_commands(task_id, Some(MENU_MAX)) {
            Ok((_, commands)) => commands,
            Err(_) => return self.say(to, FAILED),
        };
        if commands.is_empty() {
            return self.say(to, NO_RECENT);
        }
        let Ok(payload) = serde_json::to_string(&commands) else { return self.say(to, FAILED) };
        let now = crate::telegram_outbox::now_ms();
        let made = self.store.card_cancel_open(&ids::CHANNEL, task_id, RUN).and_then(|old| {
            for card in old {
                if let Some((chat, message)) = card_shown(&card) {
                    self.clear_buttons(chat, message);
                }
            }
            self.store.card_create(task_id, RUN, &ids::surface(self.chat_id, thread), &payload, now)
        });
        let Ok(card_id) = made else { return self.say(to, FAILED) };
        let buttons: Vec<Button> = commands
            .iter()
            .zip(0_u32..)
            .map(|(c, i)| Button {
                text: label(c),
                callback_data: callback::encode(Action::Run, u64::try_from(card_id).unwrap_or(0), i),
            })
            .collect();
        if !self.notify.card(thread, TAP_LINE, &keyboard_json(&buttons), card_id) {
            (self.log)("telegram: a card could not be queued");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(state: &str) -> CardRow {
        CardRow {
            id: 4,
            task_id: "t".into(),
            kind: "run".into(),
            surface: ids::surface(5, 7),
            message: Some(ids::message(90)),
            payload: r#"["a","b","c"]"#.into(),
            state: state.into(),
            created_at: 1,
        }
    }

    const TAP: Tap = Tap { chat_id: 5, thread_id: Some(7), message_id: 90 };

    #[test]
    fn a_tap_on_the_right_message_runs_the_indexed_command() {
        let d = decide(Some("r:4:2"), Some(&card("open")), &TAP);
        assert_eq!(d, Decision::Run { card_id: 4, index: 2 });
    }

    #[test]
    fn every_other_tap_is_handled() {
        let open = card("open");
        let wrong = [
            (Some("r:4:3"), Some(&open), TAP),
            (Some("r:5:0"), Some(&open), TAP),
            (Some("junk"), Some(&open), TAP),
            (None, Some(&open), TAP),
            (Some("r:4:0"), None, TAP),
            (Some("r:4:0"), Some(&open), Tap { chat_id: 6, ..TAP }),
            (Some("r:4:0"), Some(&open), Tap { thread_id: Some(8), ..TAP }),
            (Some("r:4:0"), Some(&open), Tap { thread_id: None, ..TAP }),
            (Some("r:4:0"), Some(&open), Tap { message_id: 91, ..TAP }),
        ];
        for (data, c, tap) in wrong {
            assert_eq!(decide(data, c, &tap), Decision::Handled, "{data:?} {tap:?}");
        }
        for state in ["used", "cancelled"] {
            assert_eq!(decide(Some("r:4:0"), Some(&card(state)), &TAP), Decision::Handled);
        }
        let unsent = CardRow { message: None, ..open };
        assert_eq!(decide(Some("r:4:0"), Some(&unsent), &TAP), Decision::Handled);
    }

    #[test]
    fn a_tap_of_the_wrong_kind_on_a_card_row_is_refused() {
        use crate::telegram_recover::{RECOVER_PAYLOAD, RecoverDecision, decide_recover};
        let run = card("open");
        let recover = CardRow { payload: RECOVER_PAYLOAD.into(), ..card("open") };
        let reopen = CardRow { kind: crate::telegram_reopen::REOPEN.into(), payload: String::new(), ..card("open") };
        assert_eq!(decide(Some("c:4:0"), Some(&run), &TAP), Decision::Handled);
        assert_eq!(decide_recover(Some("c:4:0"), Some(&run), &TAP), RecoverDecision::Handled);
        assert_eq!(decide(Some("r:4:0"), Some(&recover), &TAP), Decision::Handled);
        assert_eq!(decide_recover(Some("r:4:0"), Some(&recover), &TAP), RecoverDecision::Handled);
        assert_eq!(decide_recover(Some("c:4:0"), Some(&reopen), &TAP), RecoverDecision::Handled);
        assert_eq!(decide(Some("c:4:0"), Some(&reopen), &TAP), Decision::Handled);
    }

    #[test]
    fn each_refusal_has_its_fixed_line() {
        let bad = |m| AppError::InvalidInput(m);
        let cases = [
            (bad("Claude is working. Run the command when it waits"), RUN_WORKING),
            (bad("Claude waits for an answer in the terminal. Answer it first"), RUN_WAITING),
            (bad("the task has no live Claude session to type into"), RUN_NOT_LIVE),
            (bad("the command is no longer offered"), RUN_STALE),
            (AppError::TaskDone, RUN_NOT_OPEN),
            (AppError::Runtime, RUN_FAILED),
        ];
        for (e, want) in cases {
            assert_eq!(run_refusal(&e), want);
        }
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
