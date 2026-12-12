//! Telegram wiring of the run menu, reopen and recover cards, and the routing of a tap by its action.
//!
//! The cards, their rules and their lines are neutral, in `lobstah-chat` (`cards`). This file holds what is Telegram:
//! the two direct client calls, the place of a tap, the builder of the flow over the daemon store, and the use cases
//! the flows call.

use std::sync::Arc;

use lobstah_chat::cards::{ANSWER_HANDLED, Desk, MarkDone, Menu, MenuStore, NO_RECENT, Offered, Tap as CardTap, route};
use lobstah_core::channel::button::Action;
use lobstah_core::channel::ids::ActionId;
use lobstah_core::channel::permission::ANSWERED_LINE;
use lobstah_core::state::Recovery;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, CardRow, Closed, RecoverAction, Recovered, RunSource, Sent};
use lobstah_telegram::callback;
use lobstah_telegram::ids;
use lobstah_telegram::{BotClient, BotTransport, CallbackFacts};

use crate::telegram_command::{ALREADY_DONE, DONE, FAILED, lifecycle_error};
use crate::telegram_handler::{Handler, SEND_FAILED, To};
use crate::telegram_outbox::now_ms;
use crate::telegram_permission::side;
use crate::telegram_recover::list_pair;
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

    fn recovery(&self, selector: &str) -> Result<(String, Lifecycle, Recovery), AppError> {
        let task = self.state.tasks().get_task(selector)?;
        Ok((task.id.as_str().to_owned(), task.lifecycle, task.recovery))
    }

    fn interrupted(&self) -> Result<Vec<(String, String)>, AppError> {
        match self.state.tasks().recover_task("", RecoverAction::Report)? {
            Recovered::Summary(tasks) => Ok(tasks.iter().map(list_pair).collect()),
            _ => Err(AppError::Storage),
        }
    }

    fn recover(&self, task_id: &str) -> Result<Recovered, AppError> {
        self.state.tasks().recover_task(task_id, RecoverAction::Recover)
    }

    fn mark_done(&self, task_id: &str) -> MarkDone {
        match self.state.tasks().complete_if_interrupted(task_id) {
            Ok(Closed::Done(m)) => MarkDone::Done(if m.changed { DONE } else { ALREADY_DONE }),
            Ok(Closed::NotNeeded) => MarkDone::NotNeeded,
            Err(e) => MarkDone::Failed(lifecycle_error(&e)),
        }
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

/// The action of a tap, or the fixed line that answers a tap no card flow owns.
pub(crate) fn tap_action(data: Option<&str>) -> Result<ActionId, &'static str> {
    let parsed = data.and_then(callback::parse).ok_or(ANSWER_HANDLED)?;
    ActionId::parse(data.unwrap_or_default()).map_err(|_| {
        if matches!(parsed.action, Action::Perm | Action::Question) { ANSWERED_LINE } else { ANSWER_HANDLED }
    })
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
    pub(crate) fn menu(&self) -> Menu {
        let wake = self.notify.wake.clone();
        let wake = Box::new(move || {
            let _ = wake.send(());
        });
        Menu::new(Arc::new(side::Telegram), Arc::clone(&self.store) as Arc<dyn MenuStore>, now_ms, wake)
    }

    /// A tap from an allowlisted sender. Every tap is answered with a fixed text.
    pub(crate) fn callback(&self, cb: &CallbackFacts) {
        match tap_action(cb.data.as_deref()) {
            Ok(action) => self.route_tap(cb, action),
            Err(line) => self.answer(cb, line),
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

    /// A tap on a permission, question, plan, run, reopen or recover card from an allowlisted sender.
    fn route_tap(&self, cb: &CallbackFacts, action: ActionId) {
        let on = cb.thread_id.and_then(ids::thread_opt).map(|t| tapped(cb.chat_id, &t, cb.message_id));
        let wire = crate::telegram_permission::TapWire { handler: self, facts: cb };
        route(&self.notify.permission(), &self.menu(), &wire, self, &CardTap { action, on });
    }
}

#[cfg(test)]
mod tests {
    use lobstah_core::channel::button::Action;

    use super::*;

    #[test]
    fn the_callback_data_of_each_action_keeps_its_bytes() {
        let data = |a: Action| callback::encode(a, 4, 2);
        assert_eq!(data(Action::Run), "r:4:2");
        assert_eq!(data(Action::Recover), "c:4:2");
        assert_eq!(callback::parse("junk").map(|c| c.index), None);
    }

    #[test]
    fn a_tap_with_no_data_or_junk_data_is_answered_already_handled() {
        for data in [None, Some(""), Some("junk"), Some("c:x:0"), Some("c:4")] {
            assert_eq!(tap_action(data), Err("Already handled"), "{data:?}");
        }
        assert_eq!(tap_action(Some("c:4:0")).map(|a| a.as_str().to_owned()), Ok("c:4:0".to_owned()));
    }
}
