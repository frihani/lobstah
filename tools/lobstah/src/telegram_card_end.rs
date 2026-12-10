//! Card end: when an interaction ends without a tap on its card, the buttons are removed and one fixed line follows.
//!
//! The send thread runs `tick` after a quiet step. The store marks each card once, so a card is cleared once.
//! A card resolved by its own tap is never taken here: the tap path already cleared it. No log holds card text.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::Sender;

use lobstah_core::channel::Outgoing;
use lobstah_database::SqliteStore;
use lobstah_tasks::{ChannelInteractionEnds, ChannelOutbox};
use lobstah_telegram::{BotClient, UreqTransport, ids};

use crate::telegram_outbox::target;

/// The line after the buttons of an expired card are removed.
pub const EXPIRED_LINE: &str = "This prompt expired. Claude asks in the terminal.";
/// The line after the buttons of a cancelled card are removed: the turn moved on or the runtime ended.
pub const CLOSED_LINE: &str = "No longer waiting for an answer here. Check the terminal.";
/// The line after the buttons of a card are removed because the owner came to the terminal.
pub const HANDOVER_LINE: &str = "This prompt moved to the terminal, where someone is active. Answer it there.";
/// The pause between two passes.
const PERIOD_MS: i64 = 1000;

/// The fixed line for an ended state. `None` for a state that never ends a card without a tap.
#[must_use]
pub fn end_line(state: &str) -> Option<&'static str> {
    match state {
        "expired" => Some(EXPIRED_LINE),
        "cancelled" => Some(CLOSED_LINE),
        "handover" => Some(HANDOVER_LINE),
        _ => None,
    }
}

pub struct CardEnd {
    store: Arc<SqliteStore>,
    client: BotClient<Arc<UreqTransport>>,
    wake: Sender<()>,
    next_at: AtomicI64,
}

impl CardEnd {
    pub fn new(store: Arc<SqliteStore>, client: BotClient<Arc<UreqTransport>>, wake: Sender<()>) -> Self {
        Self { store, client, wake, next_at: AtomicI64::new(0) }
    }

    /// One pass: clears the buttons of every ended card once and queues its line. A failure logs nothing here.
    pub fn tick(&self, now: i64) {
        if now < self.next_at.load(Ordering::Relaxed) {
            return;
        }
        self.next_at.store(now.saturating_add(PERIOD_MS), Ordering::Relaxed);
        let Ok(ended) = self.store.interaction_take_ended(&ids::CHANNEL, now) else { return };
        for row in ended {
            // An id that is not a number cannot be cleared. The row stays marked, so it is not taken again.
            let (Some(message), Some(chat_id), Some(thread_id)) = (
                row.message.as_ref().and_then(ids::message_id),
                ids::chat_id_or_zero(row.area.as_ref()),
                ids::thread_id_or_zero(row.thread.as_ref()),
            ) else {
                continue;
            };
            let _ = self.client.clear_buttons_quick(chat_id, message);
            if let Some(line) = end_line(&row.state) {
                let queued = self.store.outbox_enqueue_direct(&target(chat_id, thread_id), &Outgoing::new(line), now);
                if queued.is_ok() {
                    let _ = self.wake.send(());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_ended_state_has_one_fixed_line_and_a_tap_state_has_none() {
        assert_eq!(end_line("expired"), Some(EXPIRED_LINE));
        assert_eq!(end_line("cancelled"), Some(CLOSED_LINE));
        assert_eq!(end_line("handover"), Some(HANDOVER_LINE));
        for state in ["resolved", "pending", ""] {
            assert_eq!(end_line(state), None, "{state}");
        }
    }

    #[test]
    fn the_lines_are_plain_and_short() {
        for line in [EXPIRED_LINE, CLOSED_LINE, HANDOVER_LINE] {
            assert!(!line.contains('\u{2014}') && line.split('.').all(|s| s.split_whitespace().count() <= 20));
        }
    }
}
