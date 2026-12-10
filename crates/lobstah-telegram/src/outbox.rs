//! The send loop (T3). It drains the outbox over traits, so a test drives it with fakes and no real time.
//!
//! Delivery is at least once: a row is marked sent only after Telegram confirms. A crash between the two repeats
//! one message. No lock is held during a call or a sleep: the stores lock for one read or write.
//! No log line holds text, a title or a token: ids, codes and fixed words only.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lobstah_core::channel::Phase;
use lobstah_core::telegram::Class;

mod farewell;
mod limit;
mod topic;

pub use limit::LoopState;
use limit::who;

use crate::client::{BotClient, BotTransport};
use crate::error::TelegramError;
use crate::poll::{BACKOFF_CAP, RETRY_AFTER_CAP, STOP_STEP};

/// Attempts after which a row is dropped. SPEC 48 gives no count. 400 is about 6 hours at the 60 second cap.
pub const MAX_ATTEMPTS: u32 = 400;
/// The age after which a row is dropped: 6 hours (SPEC 48, SPEC 81.4 rule 8), in milliseconds.
pub const MAX_AGE_MS: i64 = 6 * 60 * 60 * 1000;
/// The least time after a replacement topic was created before it may be replaced in turn: 60 seconds.
pub const RECREATE_GAP_MS: i64 = 60_000;
/// The one message a deleted task's topic gets (SPEC 31.1 step 2). SPEC gives no wording.
const FAREWELL_TEXT: &str = "This task was deleted.";
/// The one message a topic gets when it replaces a gone one at a reopen (SPEC 28).
const RECREATED_TEXT: &str = "The old topic was gone. This topic replaces it.";
/// The wait when nothing is queued. A wake ends it at once.
const IDLE_WAIT: Duration = Duration::from_secs(3600);

/// A store read or write failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreFault;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Message,
    /// Make the topic show this title in this phase.
    Topic(Phase),
    /// The farewell of a deleted task. The row holds the chat and thread, and no task.
    Farewell,
}

impl RowKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Topic(Phase::Active) => "topic_active",
            Self::Topic(Phase::Done) => "topic_done",
            Self::Topic(Phase::Archived) => "topic_archived",
            Self::Farewell => "farewell",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "message" => Self::Message,
            "topic_active" => Self::Topic(Phase::Active),
            "topic_done" => Self::Topic(Phase::Done),
            "topic_archived" => Self::Topic(Phase::Archived),
            "farewell" => Self::Farewell,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    pub id: i64,
    /// Empty for a farewell row.
    pub task_id: String,
    /// The chat and thread of a farewell row. Zero for the others.
    pub chat_id: i64,
    pub thread_id: i64,
    /// The calls of a farewell row that are done: 0 message, 1 relabel, 2 close.
    pub step: u32,
    /// The id of the first chunk of the message. A drop removes the whole group.
    pub group_id: i64,
    pub kind: RowKind,
    pub text: String,
    pub alert: bool,
    pub attempts: u32,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Topic {
    pub thread_id: i64,
    pub title: String,
    pub closed: bool,
    pub created_at_ms: i64,
    /// The earliest time a gone topic may be replaced. Negative: not until a call to the topic is confirmed.
    pub recreate_ok_at_ms: i64,
}

pub trait OutboxStore {
    /// The oldest queued row of each task whose next try is due, in id order.
    ///
    /// # Errors
    ///
    /// Fails when the store cannot be read.
    fn heads_due(&self, now_ms: i64) -> Result<Vec<OutboxRow>, StoreFault>;
    /// The earliest next try among those rows.
    ///
    /// # Errors
    ///
    /// Fails when the store cannot be read.
    fn next_due(&self) -> Result<Option<i64>, StoreFault>;
    /// # Errors
    ///
    /// Fails when the mark cannot be written. The row stays queued.
    fn mark_sent(&self, id: i64) -> Result<(), StoreFault>;
    /// # Errors
    ///
    /// Fails when the attempt cannot be written.
    fn retry_later(&self, id: i64, attempts: u32, next_try_ms: i64) -> Result<(), StoreFault>;
    /// # Errors
    ///
    /// Fails when the row cannot be removed.
    fn drop_row(&self, id: i64) -> Result<(), StoreFault>;
    /// # Errors
    ///
    /// Fails when the rows cannot be removed.
    fn drop_group(&self, task_id: &str, group_id: i64) -> Result<(), StoreFault>;
    /// Records the calls of a farewell row that are done. The default records nothing.
    ///
    /// # Errors
    ///
    /// Fails when the step cannot be written.
    fn set_step(&self, _id: i64, _step: u32) -> Result<(), StoreFault> {
        Ok(())
    }
    /// The card of a direct row. The default: none.
    ///
    /// # Errors
    ///
    /// Fails when the store cannot be read.
    fn card_of(&self, _row_id: i64) -> Result<Option<crate::cards::CardSend>, StoreFault> {
        Ok(None)
    }
    /// Stores the message id of a sent card.
    ///
    /// # Errors
    ///
    /// Fails when the id cannot be written.
    fn card_sent(&self, _card_id: i64, _message_id: i64) -> Result<(), StoreFault> {
        Ok(())
    }
}

pub trait TopicStore {
    /// # Errors
    ///
    /// Fails when the store cannot be read.
    fn topic(&self, task_id: &str) -> Result<Option<Topic>, StoreFault>;
    /// # Errors
    ///
    /// Fails when the topic cannot be written.
    fn save_topic(&self, task_id: &str, topic: &Topic) -> Result<(), StoreFault>;
    /// # Errors
    ///
    /// Fails when the topic cannot be removed.
    fn forget_topic(&self, task_id: &str) -> Result<(), StoreFault>;
    /// # Errors
    ///
    /// Fails when the title cannot be written.
    fn set_title(&self, task_id: &str, title: &str) -> Result<(), StoreFault>;
    /// # Errors
    ///
    /// Fails when the flag cannot be written.
    fn set_closed(&self, task_id: &str, closed: bool) -> Result<(), StoreFault>;
    /// # Errors
    ///
    /// Fails when the time cannot be written.
    fn set_recreate_ok_at(&self, task_id: &str, at_ms: i64) -> Result<(), StoreFault>;
    /// The title and phase of a task that has no topic yet. `None` when the task is gone.
    ///
    /// # Errors
    ///
    /// Fails when the store cannot be read.
    fn task_title(&self, task_id: &str) -> Result<Option<(String, Phase)>, StoreFault>;
}

/// The clock and the wake signal in one. `rest` returns true when woken early.
pub trait Rest {
    fn now_ms(&self) -> i64;
    fn rest(&self, d: Duration) -> bool;
}

enum Fail {
    Telegram(TelegramError),
    Store,
    Missing,
    /// The topic is gone and was made in this attempt: drop the message.
    Gone,
    /// The topic is gone and the rule allows no new one yet: drop the message.
    NoReplace,
    /// A topic was made for the task a moment ago and is not saved: wait.
    Wait,
}

impl From<TelegramError> for Fail {
    fn from(e: TelegramError) -> Self {
        Self::Telegram(e)
    }
}

#[derive(PartialEq, Eq)]
enum Flow {
    Go,
    Stop,
    /// The row waits for its topic. The loop serves the other rows first, then logs this line and waits.
    Hold(String),
}

pub struct SendLoop<'a, T> {
    pub client: &'a BotClient<T>,
    pub outbox: &'a dyn OutboxStore,
    pub topics: &'a dyn TopicStore,
    pub rest: &'a dyn Rest,
    /// One fixed or id-only line at a time. Never text.
    pub log: &'a dyn Fn(&str),
    pub stop: &'a AtomicBool,
    pub chat_id: i64,
    /// The first backoff step. Production uses one second.
    pub backoff_base: Duration,
    /// The backoff and create guards. `LoopState::default()`.
    pub state: LoopState,
}

impl<T: BotTransport> SendLoop<'_, T> {
    /// Sends until the stop flag is set or Telegram rejects the token.
    pub fn run(&self) {
        while !self.stopped() {
            let now = self.rest.now_ms();
            let Ok(rows) = self.outbox.heads_due(now) else {
                self.fault("telegram: the outbox could not be read, waiting");
                continue;
            };
            if rows.is_empty() {
                self.state.reset_waits();
                self.nap(self.idle_wait(now));
                continue;
            }
            let mut held = None; // no-mut: set when a row must wait for its topic
            for row in &rows {
                if self.stopped() {
                    return;
                }
                match self.step(row) {
                    Flow::Stop => return,
                    Flow::Hold(line) => held = Some(line),
                    Flow::Go => {}
                }
            }
            // One task that waits must not delay the rows of other tasks in the same round.
            if let Some(line) = held {
                self.fault(&line);
            }
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn idle_wait(&self, now: i64) -> Duration {
        match self.outbox.next_due() {
            Ok(Some(at)) => Duration::from_millis(u64::try_from(at.saturating_sub(now)).unwrap_or(0).max(1)),
            Ok(None) => IDLE_WAIT,
            Err(StoreFault) => self.backoff_base,
        }
    }

    /// Sleeps in steps of at most 200 ms. It ends early on the stop flag or a wake.
    fn nap(&self, total: Duration) {
        let mut left = total; // no-mut: counts down
        while !left.is_zero() && !self.stopped() {
            let step = left.min(STOP_STEP);
            if self.rest.rest(step) {
                return;
            }
            left = left.saturating_sub(step);
        }
    }

    /// Logs, then waits: the base, doubling per fault in a row up to `BACKOFF_CAP`.
    fn fault(&self, line: &str) {
        (self.log)(line);
        self.nap(self.state.next_wait(self.backoff_base));
    }

    fn step(&self, row: &OutboxRow) -> Flow {
        let age = self.rest.now_ms().saturating_sub(row.created_at_ms);
        if row.attempts >= MAX_ATTEMPTS || limit::too_old(row.kind, row.alert, age) {
            (self.log)(&format!("telegram: row {} {} dropped: limit reached", row.id, who(row)));
            self.drop_message(row);
            return Flow::Go;
        }
        match self.deliver(row) {
            Ok(()) => {
                if self.outbox.mark_sent(row.id).is_err() {
                    self.fault(&format!("telegram: row {} sent but not marked, it may repeat", row.id));
                } else {
                    self.state.reset_waits();
                }
                Flow::Go
            }
            Err(Fail::Telegram(e)) => self.failed(row, &e),
            Err(Fail::Store) => {
                self.fault("telegram: the store failed during a send, waiting");
                Flow::Go
            }
            Err(Fail::Wait) => {
                Flow::Hold(format!("telegram: row {} {}, a topic was made a moment ago, waiting", row.id, who(row)))
            }
            Err(Fail::NoReplace) => {
                (self.log)(&format!("telegram: row {} {} dropped: topic gone, no new one yet", row.id, who(row)));
                self.drop_message(row);
                Flow::Go
            }
            Err(Fail::Gone) => {
                (self.log)(&format!("telegram: row {} {} dropped: topic gone again", row.id, who(row)));
                self.drop_message(row);
                Flow::Go
            }
            Err(Fail::Missing) => {
                (self.log)(&format!("telegram: row {} {} dropped: task is gone", row.id, who(row)));
                self.drop_message(row);
                Flow::Go
            }
        }
    }

    fn failed(&self, row: &OutboxRow, e: &TelegramError) -> Flow {
        // A reply with no task has no topic to wait for: a gone thread drops it.
        let class = if row.task_id.is_empty() && e.class() == Class::TopicGone { Class::Drop } else { e.class() };
        match class {
            Class::Stop => {
                (self.log)("telegram: token rejected by Telegram, sending stopped");
                return Flow::Stop;
            }
            Class::Retry { after_secs } => self.retry(row, after_secs),
            Class::TopicGone => self.retry(row, None),
            Class::AlreadyDone | Class::Drop => {
                let code = if let TelegramError::Api { code, .. } = e { *code } else { 0 };
                (self.log)(&format!("telegram: row {} {} dropped: rejected, code {code}", row.id, who(row)));
                self.drop_message(row);
            }
        }
        Flow::Go
    }

    /// A drop of one chunk drops the rest of its message.
    fn drop_message(&self, row: &OutboxRow) {
        let done = match row.kind {
            RowKind::Message if row.task_id.is_empty() => self.outbox.drop_row(row.id),
            RowKind::Message => self.outbox.drop_group(&row.task_id, row.group_id),
            RowKind::Topic(_) | RowKind::Farewell => self.outbox.drop_row(row.id),
        };
        if done.is_err() {
            self.fault("telegram: a row could not be removed, waiting");
        }
    }

    /// The wait grows 1 s, 2 s, 4 s to 60 s. A `retry_after` can only lengthen it, up to one hour.
    fn retry(&self, row: &OutboxRow, after_secs: Option<u64>) {
        let attempts = row.attempts.saturating_add(1);
        let next = self.next_try(attempts, after_secs);
        if self.outbox.retry_later(row.id, attempts, next).is_err() {
            self.fault("telegram: a retry could not be saved, waiting");
        }
    }

    fn next_try(&self, attempts: u32, after_secs: Option<u64>) -> i64 {
        let shift = attempts.saturating_sub(1).min(16);
        let step = self.backoff_base.saturating_mul(1 << shift).min(BACKOFF_CAP);
        let asked = Duration::from_secs(after_secs.unwrap_or(0)).min(RETRY_AFTER_CAP);
        let wait = u64::try_from(step.max(asked).as_millis()).unwrap_or(u64::MAX);
        self.rest.now_ms().saturating_add(i64::try_from(wait).unwrap_or(i64::MAX))
    }

    fn deliver(&self, row: &OutboxRow) -> Result<(), Fail> {
        match row.kind {
            RowKind::Message => self.send_text(row),
            RowKind::Topic(phase) => self.sync_topic(row, phase),
            RowKind::Farewell => self.farewell(row),
        }
    }
}
