//! The recovery summary: one top-level message after a daemon start when tasks need recovery.
//!
//! It runs on the poll thread, after the boot check and the menu install, so it never delays the start.
//! It reports only. Nothing is resumed. A row queued in the last hour stops a second summary, so a crash loop sends one.

use lobstah_core::channel::Outgoing;
use lobstah_tasks::AppError;

use crate::cards::{list_lines, list_text};

/// The first line. The dedup check reads the stored rows by this prefix.
pub const HEAD: &str = "Lobstah recovered after a restart. Nothing was resumed.";
/// One summary at most in this window across daemon starts, in milliseconds.
const WINDOW_MS: i64 = 3_600_000;

/// The message for `total` tasks, or `None` when nothing needs recovery. It ends with the footer of the channel.
#[must_use]
pub fn summary_text(lines: &[Outgoing], total: usize, foot: &str) -> Option<Outgoing> {
    (total > 0).then(|| Outgoing::lines(&[Outgoing::new(HEAD), list_text(lines, total, foot)]))
}

/// The oldest queue time that still counts as a recent summary.
#[must_use]
pub const fn window_start(now_ms: i64) -> i64 {
    now_ms.saturating_sub(WINDOW_MS)
}

/// What the summary reads and writes. It has no call that resumes a task.
pub trait SummaryPort {
    /// The short id and the shaped title of each task that needs recovery.
    ///
    /// # Errors
    /// Fails as the use case fails.
    fn interrupted(&self) -> Result<Vec<(String, String)>, AppError>;
    /// True when a row that starts with `head` was queued at or after `since_ms`.
    ///
    /// # Errors
    /// Fails with [`AppError::Storage`].
    fn recent(&self, head: &str, since_ms: i64) -> Result<bool, AppError>;
    /// Queues redacted text at the top level of the chat. Returns false when the write failed.
    fn post_top(&self, text: &Outgoing) -> bool;
}

pub struct Summary<'a> {
    pub port: &'a dyn SummaryPort,
    /// The footer of the list, as the user of the channel reads it.
    pub foot: &'a str,
    /// The start of each log line.
    pub label: &'a str,
    pub log: &'a dyn Fn(&str),
}

impl Summary<'_> {
    /// Queues the summary once for this daemon start. A task title passes redaction in the list lines.
    pub fn send(&self, now_ms: i64) {
        let Ok(tasks) = self.port.interrupted() else {
            return (self.log)(&format!("{}: the recovery summary could not be built", self.label));
        };
        let Some(text) = summary_text(&list_lines(&tasks), tasks.len(), self.foot) else { return };
        match self.port.recent(HEAD, window_start(now_ms)) {
            Ok(false) => {}
            Ok(true) => return,
            Err(_) => return (self.log)(&format!("{}: the recovery summary check failed", self.label)),
        }
        self.port.post_top(&text);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::fake::lock;
    use super::*;

    fn lines(n: usize) -> Vec<Outgoing> {
        (0..n).map(|k| Outgoing::new(&format!("id{k}  title {k}"))).collect()
    }

    #[test]
    fn nothing_to_recover_sends_nothing() {
        assert!(summary_text(&[], 0, "FOOT").is_none());
    }

    #[test]
    fn one_task_gets_the_head_the_count_the_line_and_the_hint() {
        let text = summary_text(&lines(1), 1, "FOOT").unwrap();
        let rows: Vec<&str> = text.as_str().lines().collect();
        assert_eq!(rows[0], HEAD);
        assert_eq!(rows[1], "1 task(s) need recovery:");
        assert_eq!(rows[2], "id0  title 0");
        assert_eq!(rows.last().copied(), Some("FOOT"));
    }

    #[test]
    fn a_long_list_names_the_rest() {
        let text = summary_text(&lines(20), 25, "FOOT").unwrap();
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
        assert!(summary_text(&lines(2), 2, "FOOT").unwrap().as_str().starts_with(HEAD));
    }

    struct Port {
        calls: Mutex<Vec<String>>,
        interrupted: Result<Vec<(String, String)>, AppError>,
        recent: Result<bool, AppError>,
    }

    impl SummaryPort for Port {
        fn interrupted(&self) -> Result<Vec<(String, String)>, AppError> {
            lock(&self.calls).push("interrupted".to_owned());
            self.interrupted.clone()
        }
        fn recent(&self, head: &str, since_ms: i64) -> Result<bool, AppError> {
            lock(&self.calls).push(format!("recent {head} {since_ms}"));
            self.recent.clone()
        }
        fn post_top(&self, text: &Outgoing) -> bool {
            lock(&self.calls).push(format!("post {}", text.as_str().replace('\n', "|")));
            true
        }
    }

    fn run(
        interrupted: Result<Vec<(String, String)>, AppError>,
        recent: Result<bool, AppError>,
    ) -> (Vec<String>, Vec<String>) {
        let port = Port { calls: Mutex::new(Vec::new()), interrupted, recent };
        let said = Mutex::new(Vec::new());
        Summary { port: &port, foot: "FOOT", label: "chan", log: &|l| lock(&said).push(l.to_owned()) }.send(4_000_000);
        let (calls, said) = (lock(&port.calls).clone(), lock(&said).clone());
        (calls, said)
    }

    fn one() -> Vec<(String, String)> {
        vec![("id0".to_owned(), "title 0".to_owned())]
    }

    #[test]
    fn the_summary_reads_checks_then_posts_once_and_resumes_nothing() {
        let (calls, said) = run(Ok(one()), Ok(false));
        let post = format!("post {HEAD}|1 task(s) need recovery:|id0  title 0|FOOT");
        assert_eq!(calls, ["interrupted".to_owned(), format!("recent {HEAD} 400000"), post]);
        assert!(said.is_empty());
    }

    #[test]
    fn a_summary_queued_in_the_last_hour_stops_a_second_one() {
        let (calls, said) = run(Ok(one()), Ok(true));
        assert_eq!(calls, ["interrupted".to_owned(), format!("recent {HEAD} 400000")]);
        assert!(said.is_empty());
    }

    #[test]
    fn nothing_to_recover_posts_nothing_and_reads_no_row() {
        let (calls, said) = run(Ok(vec![]), Ok(false));
        assert_eq!(calls, ["interrupted"]);
        assert!(said.is_empty());
    }

    #[test]
    fn a_failed_read_logs_one_fixed_line_and_a_failed_check_logs_another() {
        let (calls, said) = run(Err(AppError::Storage), Ok(false));
        assert_eq!(calls, ["interrupted"]);
        assert_eq!(said, ["chan: the recovery summary could not be built"]);
        let (calls, said) = run(Ok(one()), Err(AppError::Storage));
        assert_eq!(calls.len(), 2);
        assert_eq!(said, ["chan: the recovery summary check failed"]);
    }
}
