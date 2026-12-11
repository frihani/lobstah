//! The sender loop of one channel. It drains the outbox through `&dyn Channel` and two store traits, so a test
//! drives it with fakes and no real time. It holds no platform name and no platform type.
//!
//! Delivery is at least once: a row is marked sent only after the channel confirms. A crash between the two repeats
//! one message. No lock is held during a call or a sleep: the stores lock for one read or write.
//! No log line holds text, a title or a secret: ids, short reasons and fixed words only.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lobstah_delivery::{Channel, DeliveryError};

mod farewell;
mod limit;
mod store;
mod surface;
#[cfg(test)]
mod tests;

pub use limit::LoopState;
use limit::who;
pub use store::{CardSend, OutRow, OutboxStore, Rest, RowKind, StoreFault, SurfaceStore};

/// Attempts after which a row is dropped. About 6 hours at the 60 second cap.
pub const MAX_ATTEMPTS: u32 = 400;
/// The age after which a row of plain text is dropped: 6 hours, in milliseconds.
pub const MAX_AGE_MS: i64 = 6 * 60 * 60 * 1000;
/// The least time after a replacement surface was created before it may be replaced in turn: 60 seconds.
pub const RECREATE_GAP_MS: i64 = 60_000;
/// The longest wait after a failed attempt or a store fault.
pub const BACKOFF_CAP: Duration = Duration::from_secs(60);
/// The longest wait a `Retry` from the channel can ask for: one hour.
pub const RETRY_AFTER_CAP: Duration = Duration::from_secs(3600);
/// The longest single rest step. It ends early on the stop flag.
pub const STOP_STEP: Duration = Duration::from_millis(200);
/// The one message a deleted task's surface gets. SPEC gives no wording.
const FAREWELL_TEXT: &str = "This task was deleted.";
/// The wait when nothing is queued. A wake ends it at once.
const IDLE_WAIT: Duration = Duration::from_secs(3600);

enum Fail {
    Delivery(DeliveryError),
    Store,
    Missing,
    /// The surface is gone and was made in this attempt: drop the message.
    Gone,
    /// The surface is gone and the rule allows no new one yet: drop the message.
    NoReplace,
    /// A surface was made for the task a moment ago and is not saved: wait.
    Wait,
    /// The row needs a place and has none.
    NoPlace,
}

impl From<DeliveryError> for Fail {
    fn from(e: DeliveryError) -> Self {
        Self::Delivery(e)
    }
}

#[derive(PartialEq, Eq)]
enum Flow {
    Go,
    Stop,
    /// The row waits for its surface. The loop serves the other rows first, then logs this line and waits.
    Hold(String),
}

/// The loop of one channel. The title limit comes from `limits()`. The loop sends one message per row, and the channel rejects an over-long text.
pub struct SendLoop<'a> {
    /// The channel to send through.
    pub channel: &'a dyn Channel,
    /// The outbox of this channel.
    pub outbox: &'a dyn OutboxStore,
    /// The surfaces of this channel.
    pub surfaces: &'a dyn SurfaceStore,
    /// The clock, the wake signal and the rest step hook.
    pub rest: &'a dyn Rest,
    /// One fixed or id-only line at a time. Never text.
    pub log: &'a dyn Fn(&str),
    /// Set to end the loop.
    pub stop: &'a AtomicBool,
    /// The one message a surface gets when it replaces a gone one at a reopen.
    pub replaced_notice: &'a str,
    /// The first backoff step. Production uses one second.
    pub backoff_base: Duration,
    /// The backoff and create guards. `LoopState::default()`.
    pub state: LoopState,
}

impl SendLoop<'_> {
    /// Sends until the stop flag is set or the channel refuses its credentials.
    pub fn run(&self) {
        while !self.stopped() {
            let now = self.rest.now_ms();
            let Ok(rows) = self.outbox.heads_due(now) else {
                self.fault("the outbox could not be read, waiting");
                continue;
            };
            if rows.is_empty() {
                self.state.reset_waits();
                self.nap(self.idle_wait(now));
                continue;
            }
            let mut held = None; // no-mut: set when a row must wait for its surface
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

    /// Logs one line, led by the channel name.
    fn note(&self, what: &str) {
        (self.log)(&format!("{}: {what}", self.channel.name()));
    }

    fn idle_wait(&self, now: i64) -> Duration {
        match self.outbox.next_due() {
            Ok(Some(at)) => Duration::from_millis(u64::try_from(at.saturating_sub(now)).unwrap_or(0).max(1)),
            Ok(None) => IDLE_WAIT,
            Err(StoreFault) => self.backoff_base,
        }
    }

    /// Rests in steps of at most `STOP_STEP`. It ends early on the stop flag or a wake.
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
        self.note(line);
        self.nap(self.state.next_wait(self.backoff_base));
    }

    fn step(&self, row: &OutRow) -> Flow {
        let age = self.rest.now_ms().saturating_sub(row.created_at_ms);
        if row.attempts >= MAX_ATTEMPTS || limit::too_old(row.kind, row.alert, age) {
            return self.drop_for(row, "limit reached");
        }
        match self.deliver(row) {
            Ok(()) => {
                if self.outbox.mark_sent(row.id).is_err() {
                    self.fault(&format!("row {} sent but not marked, it may repeat", row.id));
                } else {
                    self.state.reset_waits();
                }
                Flow::Go
            }
            Err(Fail::Delivery(e)) => self.failed(row, &e),
            Err(Fail::Store) => {
                self.fault("the store failed during a send, waiting");
                Flow::Go
            }
            Err(Fail::Wait) => {
                Flow::Hold(format!("row {} {}, a surface was made a moment ago, waiting", row.id, who(row)))
            }
            Err(Fail::NoReplace) => self.drop_for(row, "surface gone, no new one yet"),
            Err(Fail::Gone) => self.drop_for(row, "surface gone again"),
            Err(Fail::Missing) => self.drop_for(row, "task is gone"),
            Err(Fail::NoPlace) => self.drop_for(row, "no place to send to"),
        }
    }

    fn drop_for(&self, row: &OutRow, why: &str) -> Flow {
        self.note(&format!("row {} {} dropped: {why}", row.id, who(row)));
        self.drop_message(row);
        Flow::Go
    }

    fn failed(&self, row: &OutRow, e: &DeliveryError) -> Flow {
        match e {
            DeliveryError::Auth => {
                self.note("credentials refused by the channel, sending stopped");
                return Flow::Stop;
            }
            DeliveryError::Retry { after_ms } => self.retry(row, Some(*after_ms)),
            DeliveryError::Down(_) => self.retry(row, None),
            // A reply with no task has no surface to wait for: a gone place drops it.
            DeliveryError::Gone if !row.task_id.is_empty() => self.retry(row, None),
            DeliveryError::Gone | DeliveryError::Unchanged | DeliveryError::Rejected(_) => {
                return self.drop_for(row, &e.to_string());
            }
        }
        Flow::Go
    }

    /// A drop of one chunk drops the rest of its message.
    fn drop_message(&self, row: &OutRow) {
        let done = match row.kind {
            RowKind::Message if row.task_id.is_empty() => self.outbox.drop_row(row.id),
            RowKind::Message => self.outbox.drop_group(&row.task_id, row.group_id),
            RowKind::Surface(_) | RowKind::Farewell => self.outbox.drop_row(row.id),
        };
        if done.is_err() {
            self.fault("a row could not be removed, waiting");
        }
    }

    /// The wait grows 1 s, 2 s, 4 s to 60 s. A `Retry` can only lengthen it, up to one hour.
    fn retry(&self, row: &OutRow, after_ms: Option<u64>) {
        let attempts = row.attempts.saturating_add(1);
        let next = self.next_try(attempts, after_ms);
        if self.outbox.retry_later(row.id, attempts, next).is_err() {
            self.fault("a retry could not be saved, waiting");
        }
    }

    fn next_try(&self, attempts: u32, after_ms: Option<u64>) -> i64 {
        let shift = attempts.saturating_sub(1).min(16);
        let step = self.backoff_base.saturating_mul(1 << shift).min(BACKOFF_CAP);
        let asked = Duration::from_millis(after_ms.unwrap_or(0)).min(RETRY_AFTER_CAP);
        let wait = u64::try_from(step.max(asked).as_millis()).unwrap_or(u64::MAX);
        self.rest.now_ms().saturating_add(i64::try_from(wait).unwrap_or(i64::MAX))
    }

    fn deliver(&self, row: &OutRow) -> Result<(), Fail> {
        match row.kind {
            RowKind::Message => self.send_text(row),
            RowKind::Surface(phase) => self.sync_surface(row, phase),
            RowKind::Farewell => self.farewell(row),
        }
    }
}
