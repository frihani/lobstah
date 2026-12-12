//! Telegram wiring of the run menu and reopen cards, and the routing of a tap by its action.
//!
//! The cards, their rules and their lines are neutral, in `lobstah-chat` (`cards`). This file holds what is Telegram:
//! the two direct client calls, the place of a tap, the builder of the flow over the daemon store, and the use cases
//! the flows call. A recover tap keeps its path here until its slice moves.

use std::sync::Arc;

use lobstah_chat::cards::{
    ANSWER_HANDLED, ANSWER_NOT_RUN, Desk, Menu, MenuStore, NO_RECENT, Offered, Tap as CardTap, route,
};
use lobstah_core::channel::button::Action;
use lobstah_core::channel::ids::ActionId;
use lobstah_core::channel::permission::ANSWERED_LINE;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, CardRow, ChannelCards, RunSource, Sent};
use lobstah_telegram::callback;
use lobstah_telegram::ids;
use lobstah_telegram::{BotClient, BotTransport, CallbackFacts};

use crate::telegram_command::FAILED;
use crate::telegram_handler::{Handler, SEND_FAILED, To};
use crate::telegram_outbox::now_ms;
use crate::telegram_permission::side;
use crate::telegram_rows::{card_shown, tapped};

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

impl Desk for Handler {
    fn recent_commands(&self, task_id: &str, max: usize) -> Result<Vec<String>, AppError> {
        self.state.tasks().task_commands(task_id, Some(max)).map(|(_, commands)| commands)
    }

    fn run_command(&self, task_id: &str, command: &str) -> Result<(), AppError> {
        self.state.tasks().run_command(task_id, command, RunSource::Offer).map(|_| ())
    }

    fn reopen(&self, task_id: &str, text: &str) -> Result<Option<Sent>, AppError> {
        self.state.tasks().reopen_with_input(task_id, text, "telegram")
    }

    fn lifecycle(&self, selector: &str) -> Result<(String, Lifecycle), AppError> {
        let task = self.state.tasks().get_task(selector)?;
        Ok((task.id.as_str().to_owned(), task.lifecycle))
    }

    fn clear_card(&self, card: &CardRow) {
        if let Some((chat, message)) = card_shown(card) {
            self.clear_buttons(chat, message);
        }
    }

    fn log_line(&self, line: &str) {
        (self.log)(line);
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

    /// The run menu and reopen card flows of this channel over the daemon store.
    fn menu(&self) -> Menu {
        let wake = self.notify.wake.clone();
        let wake = Box::new(move || {
            let _ = wake.send(());
        });
        Menu::new(Arc::new(side::Telegram), Arc::clone(&self.store) as Arc<dyn MenuStore>, now_ms, wake)
    }

    /// A tap from an allowlisted sender. Every tap is answered with a fixed text.
    pub(crate) fn callback(&self, cb: &CallbackFacts) {
        let tap = Tap { chat_id: cb.chat_id, thread_id: cb.thread_id, message_id: cb.message_id };
        let Some(parsed) = cb.data.as_deref().and_then(callback::parse) else {
            return self.answer(cb, ANSWER_HANDLED);
        };
        if parsed.action == Action::Recover {
            return self.recover_route(cb, i64::try_from(parsed.card_id).ok(), &tap);
        }
        let action = cb.data.as_deref().and_then(|d| ActionId::parse(d).ok());
        let Some(action) = action else {
            let line =
                if matches!(parsed.action, Action::Perm | Action::Question) { ANSWERED_LINE } else { ANSWER_HANDLED };
            return self.answer(cb, line);
        };
        self.route_tap(cb, &tap, action);
    }

    /// A tap on a recover card: the card is found here, and any other card is refused.
    fn recover_route(&self, cb: &CallbackFacts, id: Option<i64>, tap: &Tap) {
        let card = match id.map(|id| self.store.card(&ids::CHANNEL, id)) {
            Some(Err(_)) => {
                (self.log)("telegram: the card lookup failed");
                return self.answer(cb, ANSWER_NOT_RUN);
            }
            Some(Ok(card)) => card,
            None => None,
        };
        let recover = card.filter(|c| {
            c.kind == crate::telegram_recover::RECOVER && c.payload == crate::telegram_recover::RECOVER_PAYLOAD
        });
        match recover {
            Some(recover) => self.recover_tap(cb, &recover, tap),
            None => self.answer(cb, ANSWER_HANDLED),
        }
    }

    /// `/run` with no argument: offers up to three recent commands of the task as buttons.
    pub(crate) fn run_menu(&self, to: &To<'_>, thread: i64, task_id: &str) {
        match self.menu().offer(self, &ids::surface(self.chat_id, thread), task_id) {
            Offered::Queued => {}
            Offered::NoRecent => self.say(to, NO_RECENT),
            Offered::Failed => self.say(to, FAILED),
        }
    }

    /// A text for a done or archived task: one card with the text kept locally and two buttons.
    pub(crate) fn reopen_card(&self, selector: &str, text: &str, to: &To<'_>) {
        let To::Thread(thread) = *to else { return self.say(to, SEND_FAILED) };
        if self.menu().ask_reopen(self, &ids::surface(self.chat_id, thread), selector, text).is_err() {
            self.say(to, SEND_FAILED);
        }
    }

    /// A tap on a permission, question, plan, run or reopen card from an allowlisted sender.
    fn route_tap(&self, cb: &CallbackFacts, tap: &Tap, action: ActionId) {
        let on = tap.thread_id.and_then(ids::thread_opt).map(|t| tapped(cb.chat_id, &t, cb.message_id));
        let wire = crate::telegram_permission::TapWire { handler: self, facts: cb };
        route(&self.notify.permission(), &self.menu(), &wire, self, &CardTap { action, on });
    }
}

#[cfg(test)]
mod tests {
    use lobstah_core::channel::button::Action;

    use super::*;
    use crate::telegram_recover::{RECOVER_PAYLOAD, RecoverDecision, decide_recover};

    fn card(kind: &str, payload: &str) -> CardRow {
        CardRow {
            id: 4,
            task_id: "t".into(),
            kind: kind.into(),
            surface: ids::surface(5, 7),
            message: Some(ids::message(90)),
            payload: payload.into(),
            state: "open".into(),
            created_at: 1,
        }
    }

    const TAP: Tap = Tap { chat_id: 5, thread_id: Some(7), message_id: 90 };

    #[test]
    fn a_tap_of_the_wrong_kind_on_a_card_row_is_refused() {
        let run = card("run", r#"["a","b","c"]"#);
        let recover = card("run", RECOVER_PAYLOAD);
        let reopen = card("reopen", "");
        assert_eq!(decide_recover(Some("c:4:0"), Some(&run), &TAP), RecoverDecision::Handled);
        assert_eq!(decide_recover(Some("r:4:0"), Some(&recover), &TAP), RecoverDecision::Handled);
        assert_eq!(decide_recover(Some("c:4:0"), Some(&reopen), &TAP), RecoverDecision::Handled);
    }

    #[test]
    fn the_callback_data_of_each_action_keeps_its_bytes() {
        let data = |a: Action| callback::encode(a, 4, 2);
        assert_eq!(data(Action::Run), "r:4:2");
        assert_eq!(data(Action::Recover), "c:4:2");
        assert_eq!(callback::parse("junk").map(|c| c.index), None);
    }
}
