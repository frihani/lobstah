//! Permission cards on Telegram: the wiring of the neutral flow in `lobstah-chat` (`cards`).
//!
//! The card, the outcome, the tap rules and the card end are neutral. This file holds what is Telegram or wiring: the
//! test override of the expiry, the builder of the flow over the daemon store, and the replies of one tap.

use std::sync::Arc;

use lobstah_chat::cards::{CardStore, Config, Env, Permission, Tap as CardTap, Tapped, Wire};
use lobstah_chat::fanout::Cards;
use lobstah_core::channel::ids::ActionId;
use lobstah_core::channel::permission::ANSWERED_LINE;
use lobstah_tasks::InteractionRow;
use lobstah_telegram::CallbackFacts;
use lobstah_telegram::callback::Callback;
use lobstah_telegram::ids;

use crate::telegram_card::Tap;
use crate::telegram_handler::{Handler, To};
use crate::telegram_outbox::{Notify, now_ms};
use crate::telegram_rows::{interaction_thread, tapped};

#[path = "telegram_plan.rs"]
pub(crate) mod plan;
#[path = "telegram_question.rs"]
pub(crate) mod question;
#[path = "telegram_side.rs"]
pub(crate) mod side;

use lobstah_chat::cards::HOOK_SLACK_MS;
pub use lobstah_chat::cards::expiry_ms;

/// Test-only override of the expiry. A loopback Telegram base honors it, the production base does not.
pub const EXPIRY_ENV: &str = "LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS";

impl Notify {
    /// The permission flow of this channel over the daemon store. The question and plan flows stay here.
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
        Permission::new(Arc::new(side::Telegram), store, Arc::clone(self) as Arc<dyn Cards>, cfg, env)
    }
}

/// The replies of one tap: the answer and the button clearing are direct client calls, the line is queued.
struct TapWire<'a> {
    handler: &'a Handler,
    facts: &'a CallbackFacts,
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

    fn turn_answered(&self, task_id: &str) -> bool {
        self.handler.state.tasks().permission_answered(task_id).is_ok()
    }
}

impl Handler {
    /// A tap on a permission card from an allowlisted sender.
    pub(crate) fn permission_tap(&self, cb: &CallbackFacts, perm: &Callback, tap: &Tap) {
        let Some(action) = cb.data.as_deref().and_then(|d| ActionId::parse(d).ok()) else {
            return self.answer(cb, ANSWERED_LINE);
        };
        let on = tap.thread_id.and_then(ids::thread_opt).map(|t| tapped(cb.chat_id, &t, cb.message_id));
        let wire = TapWire { handler: self, facts: cb };
        match self.notify.permission().tap(&wire, &CardTap { action, on }) {
            Tapped::Done => {}
            Tapped::Other(row) => self.plan_tap(cb, perm, tap, Some(&row)),
        }
    }
}

/// The answer a tap asks for, for the tests of the plan and question cards. It reads no store.
#[cfg(test)]
pub(crate) fn decide(cb: &Callback, row: Option<&InteractionRow>, tap: &Tap, now: i64) -> Option<bool> {
    let on = tap.thread_id.and_then(ids::thread_opt).map(|t| tapped(tap.chat_id, &t, tap.message_id));
    lobstah_chat::cards::decide(cb.card_id, cb.index, row, on.as_ref(), now)
}
