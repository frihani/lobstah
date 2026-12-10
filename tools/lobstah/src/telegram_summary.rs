//! The recovery summary: one General message after a daemon start when tasks need recovery.
//!
//! It runs on the poll thread, after the boot check and the menu install, so it never delays the start.
//! It reports only. Nothing is resumed. A row queued in the last hour stops a second summary, so a crash loop sends one.

use lobstah_core::channel::Outgoing;
use lobstah_tasks::ChannelOutbox;
use lobstah_tasks::{RecoverAction, Recovered};
use lobstah_telegram::ids;

use crate::telegram_handler::Handler;
use crate::telegram_recover::{list_lines, list_text};

/// The first line. The dedup check reads the stored rows by this prefix.
pub const HEAD: &str = "Lobstah recovered after a restart. Nothing was resumed.";
/// One summary at most in this window across daemon starts, in milliseconds.
const WINDOW_MS: i64 = 3_600_000;
/// The thread id the Bot API takes for General: none.
const GENERAL_REPLY: i64 = 0;

/// The message for `total` tasks, or `None` when nothing needs recovery. It ends with the `/recover` hint.
pub(crate) fn summary_text(lines: &[Outgoing], total: usize) -> Option<Outgoing> {
    (total > 0).then(|| Outgoing::lines(&[Outgoing::new(HEAD), list_text(lines, total)]))
}

/// The oldest queue time that still counts as a recent summary.
pub(crate) const fn window_start(now_ms: i64) -> i64 {
    now_ms.saturating_sub(WINDOW_MS)
}

impl Handler {
    /// Queues the summary once for this daemon start. A task title passes redaction in the list lines.
    pub(crate) fn send_recovery_summary(&self, now_ms: i64) {
        let Ok(Recovered::Summary(tasks)) = self.state.tasks().recover_task("", RecoverAction::Report) else {
            return (self.log)("telegram: the recovery summary could not be built");
        };
        let Some(text) = summary_text(&list_lines(&tasks), tasks.len()) else { return };
        match self.store.outbox_row_since(&ids::CHANNEL, HEAD, window_start(now_ms)) {
            Ok(false) => {}
            Ok(true) => return,
            Err(_) => return (self.log)("telegram: the recovery summary check failed"),
        }
        self.notify.reply_out(GENERAL_REPLY, &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(n: usize) -> Vec<Outgoing> {
        (0..n).map(|k| Outgoing::new(&format!("id{k}  title {k}"))).collect()
    }

    #[test]
    fn nothing_to_recover_sends_nothing() {
        assert!(summary_text(&[], 0).is_none());
    }

    #[test]
    fn one_task_gets_the_head_the_count_the_line_and_the_hint() {
        let text = summary_text(&lines(1), 1).unwrap();
        let rows: Vec<&str> = text.as_str().lines().collect();
        assert_eq!(rows[0], HEAD);
        assert_eq!(rows[1], "1 task(s) need recovery:");
        assert_eq!(rows[2], "id0  title 0");
        assert_eq!(rows.last().copied(), Some(crate::telegram_recover::LIST_FOOT));
    }

    #[test]
    fn a_long_list_names_the_rest() {
        let text = summary_text(&lines(20), 25).unwrap();
        assert!(text.as_str().contains("25 task(s) need recovery:"));
        assert!(text.as_str().contains("and 5 more"));
        assert!(!text.as_str().contains("title 20"));
    }

    #[test]
    fn the_window_is_one_hour_and_saturates() {
        assert_eq!(window_start(4_000_000), 400_000);
        assert_eq!(window_start(i64::MIN), i64::MIN);
    }

    #[test]
    fn the_head_is_the_start_of_every_summary() {
        assert!(summary_text(&lines(2), 2).unwrap().as_str().starts_with(HEAD));
    }
}
