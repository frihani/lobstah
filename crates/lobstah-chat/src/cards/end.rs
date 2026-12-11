//! Card end: when an interaction ends without a tap on its card, the buttons are removed and one fixed line follows.
//!
//! The send thread runs `tick` after a quiet step. The store marks each card once, so a card is cleared once.
//! A card resolved by its own tap is never taken here: the tap path already cleared it. No log holds card text.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use lobstah_core::channel::Outgoing;
use lobstah_delivery::{Channel, Urgency};

use super::{CardStore, Env, Side};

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
    store: Arc<dyn CardStore>,
    side: Arc<dyn Side>,
    channel: Arc<dyn Channel>,
    env: Env,
    next_at: AtomicI64,
}

impl CardEnd {
    #[must_use]
    pub fn new(store: Arc<dyn CardStore>, side: Arc<dyn Side>, channel: Arc<dyn Channel>, env: Env) -> Self {
        Self { store, side, channel, env, next_at: AtomicI64::new(0) }
    }

    /// One pass: clears the buttons of every ended card once and queues its line. A failure logs nothing here.
    pub fn tick(&self, now: i64) {
        if now < self.next_at.load(Ordering::Relaxed) {
            return;
        }
        self.next_at.store(now.saturating_add(PERIOD_MS), Ordering::Relaxed);
        let Ok(ended) = self.store.take_ended(self.side.name(), now) else { return };
        for row in ended {
            // An id that cannot be used cannot be cleared. The row stays marked, so it is not taken again.
            let Some((at, to)) = self.side.ended(&row) else { continue };
            let _ = self.channel.clear_buttons(&at, Urgency::Quick);
            if let Some(line) = end_line(&row.state)
                && self.store.enqueue_direct(&to, &Outgoing::new(line), now).is_ok()
            {
                (self.env.wake)();
            }
        }
    }
}
