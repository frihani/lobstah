//! Permission cards on Telegram: the wiring of the neutral flow in `lobstah-chat` (`cards`).
//!
//! The card, the outcome, the tap rules and the card end are neutral. This file holds what is Telegram or wiring: the
//! test override of the expiry, the builder of the flow over the daemon store, and the replies of one tap.

use std::sync::Arc;

use lobstah_chat::cards::{CardStore, Config, Env, Permission, Wire};
use lobstah_tasks::{CardRow, InteractionRow};
use lobstah_telegram::CallbackFacts;

use crate::telegram_handler::{Handler, To};
use crate::telegram_outbox::{Notify, now_ms};
use crate::telegram_rows::{card_thread, interaction_thread};

#[path = "telegram_side.rs"]
pub(crate) mod side;

pub use lobstah_chat::cards::expiry_ms;

/// Test-only override of the expiry. A loopback Telegram base honors it, the production base does not.
pub const EXPIRY_ENV: &str = "LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS";

impl Notify {
    /// The card flows of this channel (permission, question and plan) over the daemon store.
    pub(crate) fn permission(self: &Arc<Self>) -> Permission {
        let wake = self.wake.clone();
        let env = Env {
            now_ms,
            log: crate::daemon::log_sink(),
            wake: Box::new(move || {
                let _ = wake.send(());
            }),
        };
        let cfg = Config {
            enabled: self.permission_cards,
            expiry_ms: self.permission_expiry_ms,
            presence_window_s: self.presence_window_s,
        };
        let store = Arc::clone(&self.store) as Arc<dyn CardStore>;
        Permission::new(Arc::new(side::Telegram), store, cfg, env)
    }
}

/// The replies of one tap: the answer and the button clearing are direct client calls, the line is queued.
pub(crate) struct TapWire<'a> {
    pub(crate) handler: &'a Handler,
    pub(crate) facts: &'a CallbackFacts,
}

impl Wire for TapWire<'_> {
    fn answer(&self, line: &str) {
        self.handler.answer(self.facts, line);
    }

    fn clear(&self) {
        self.handler.clear_buttons(self.facts.chat_id, self.facts.message_id);
    }

    fn say(&self, row: &InteractionRow, line: &str) {
        if let Some(thread) = interaction_thread(row) {
            self.handler.say(&To::Thread(thread), line);
        }
    }

    fn say_card(&self, card: &CardRow, line: &str) {
        if let Some(thread) = card_thread(card) {
            self.handler.say(&To::Thread(thread), line);
        }
    }

    fn turn_answered(&self, task_id: &str) -> bool {
        self.handler.state.tasks().permission_answered(task_id).is_ok()
    }

    fn question_answered(&self, task_id: &str) -> bool {
        self.handler.state.tasks().question_answered(task_id).is_ok()
    }
}
