//! The recovery summary on Telegram: the port of the neutral flow in `lobstah_chat::sweeps`, and its Telegram footer.
//!
//! It runs on the poll thread, after the boot check and the menu install, so it never delays the start.

use lobstah_chat::cards::Desk;
use lobstah_chat::sweeps::{Summary, SummaryPort};
use lobstah_core::channel::Outgoing;
use lobstah_tasks::{AppError, ChannelOutbox};
use lobstah_telegram::ids;

use crate::telegram_handler::Handler;
use crate::telegram_recover::LIST_FOOT;

/// The thread id the Bot API takes for General: none.
const GENERAL_REPLY: i64 = 0;

impl SummaryPort for Handler {
    fn interrupted(&self) -> Result<Vec<(String, String)>, AppError> {
        Desk::interrupted(self)
    }

    fn recent(&self, head: &str, since_ms: i64) -> Result<bool, AppError> {
        self.store.outbox_row_since(&ids::CHANNEL, head, since_ms)
    }

    fn post_top(&self, text: &Outgoing) -> bool {
        self.notify.reply_out(GENERAL_REPLY, text)
    }
}

impl Handler {
    /// Queues the summary once for this daemon start. A task title passes redaction in the list lines.
    pub(crate) fn send_recovery_summary(&self, now_ms: i64) {
        Summary { port: self, foot: LIST_FOOT, label: ids::CHANNEL.as_str(), log: &*self.log }.send(now_ms);
    }
}

#[cfg(test)]
mod tests {
    use lobstah_chat::sweeps::summary_text;

    use super::*;

    #[test]
    fn the_telegram_summary_ends_with_the_recover_hint() {
        let lines = [Outgoing::new("id0  title 0")];
        let text = summary_text(&lines, 1, LIST_FOOT).unwrap();
        assert_eq!(text.as_str().lines().last(), Some(LIST_FOOT));
    }
}
