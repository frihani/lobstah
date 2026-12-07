//! The `getUpdates` loop. It runs over traits, so a test drives it with fakes and no real time.
//!
//! It holds no lock during a network call. Each update is classified first, its next offset is stored
//! before the handler runs (at most once across restarts), and a dropped update gets no reply.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lobstah_core::telegram::{Verdict, classify};

use crate::client::{Batch, BotClient, BotTransport, LONG_POLL_SECS, UPDATES_LIMIT, UPDATES_LIMIT_ONE};
use crate::error::TelegramError;
use crate::update::Incoming;

/// The longest wait after a failure.
pub const BACKOFF_CAP: Duration = Duration::from_secs(60);
/// The longest wait taken from a 429 `retry_after`, one hour.
pub const RETRY_AFTER_CAP: Duration = Duration::from_secs(3600);
/// The longest single sleep. The stop flag is checked between steps.
pub const STOP_STEP: Duration = Duration::from_millis(200);

/// The offset could not be read or written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OffsetError;

/// Where the next update offset lives. The database adapter is in the tool crate.
pub trait OffsetStore {
    /// # Errors
    ///
    /// Fails when the stored offset cannot be read.
    fn load(&self) -> Result<i64, OffsetError>;
    /// Stores `next`. The store never lowers its value.
    ///
    /// # Errors
    ///
    /// Fails when the offset cannot be written.
    fn store(&self, next: i64) -> Result<(), OffsetError>;
}

/// Gets each accepted update, in order, after its offset is stored.
pub trait UpdateHandler {
    fn accepted(&self, update_id: i64);
    /// The content of an accepted update, called right after `accepted`. The default does nothing.
    fn incoming(&self, _update: &Incoming) {}
}

/// The clock and the jitter source, so a test needs no real time.
pub trait Pacer {
    fn sleep(&self, d: Duration);
    fn jitter(&self) -> u64;
}

/// Real time. The jitter comes from the clock and a counter.
#[derive(Default)]
pub struct SystemPacer {
    count: AtomicU64,
}

impl Pacer for SystemPacer {
    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn jitter(&self) -> u64 {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::from(d.subsec_nanos()));
        nanos.wrapping_add(self.count.fetch_add(1, Ordering::Relaxed).wrapping_mul(7919))
    }
}

/// The configured ids. A zero accepts nothing.
#[derive(Clone, Copy, Debug)]
pub struct Allowed {
    pub user_id: i64,
    pub chat_id: i64,
}

/// Doubles from `base` to the cap, less up to a quarter for jitter. A success resets it.
struct Backoff {
    base: Duration,
    failures: Cell<u32>,
}

impl Backoff {
    fn next(&self, jitter: u64) -> Duration {
        let shift = self.failures.get().min(16);
        self.failures.set(self.failures.get().saturating_add(1));
        let full = self.base.saturating_mul(1 << shift).min(BACKOFF_CAP);
        let quarter = u64::try_from(full.as_millis() / 4).unwrap_or(0);
        full.saturating_sub(Duration::from_millis(jitter % (quarter + 1)))
    }

    fn reset(&self) {
        self.failures.set(0);
    }
}

pub struct Poller<'a, T> {
    pub client: &'a BotClient<T>,
    pub store: &'a dyn OffsetStore,
    pub handler: &'a dyn UpdateHandler,
    pub pacer: &'a dyn Pacer,
    /// One fixed or id-only line at a time. Never message text.
    pub log: &'a dyn Fn(&str),
    pub stop: &'a AtomicBool,
    pub allowed: Allowed,
    /// The first backoff step. Production uses one second.
    pub backoff_base: Duration,
}

impl<T: BotTransport> Poller<'_, T> {
    /// Polls until the stop flag is set or the token is rejected.
    pub fn run(&self) {
        let Ok(start) = self.store.load() else {
            (self.log)("telegram: the stored offset could not be read, polling stopped");
            return;
        };
        let mut offset = start; // no-mut: moves forward with each update
        let backoff = Backoff { base: self.backoff_base, failures: Cell::new(0) };
        while !self.stop.load(Ordering::Relaxed) {
            let wait = match self.fetch(offset) {
                Ok(batch) => {
                    let (next, saved) = self.handle_batch(&batch, offset);
                    offset = next;
                    self.after_batch(saved, batch.skipped, &backoff)
                }
                Err(TelegramError::TooLarge) => {
                    let (next, wait) = self.skip_oversize(offset, &backoff);
                    offset = next;
                    wait
                }
                Err(TelegramError::TokenRejected) => {
                    (self.log)("telegram: token rejected by Telegram, polling stopped");
                    return;
                }
                Err(e) => Some(self.after_error(&e, &backoff)),
            };
            if let Some(d) = wait {
                self.sleep(d);
            }
        }
    }

    /// One poll. A reply over the cap is retried once with limit 1.
    fn fetch(&self, offset: i64) -> Result<Batch, TelegramError> {
        match self.client.get_updates(offset, LONG_POLL_SECS, UPDATES_LIMIT) {
            Err(TelegramError::TooLarge) => self.client.get_updates(offset, LONG_POLL_SECS, UPDATES_LIMIT_ONE),
            other => other,
        }
    }

    /// The wait after a batch. A skipped item or an unsaved offset waits a backoff step.
    fn after_batch(&self, saved: bool, skipped: usize, backoff: &Backoff) -> Option<Duration> {
        if skipped > 0 {
            (self.log)(&format!("telegram: {skipped} update items skipped, no integer update_id"));
        }
        if saved && skipped == 0 {
            backoff.reset();
            return None;
        }
        Some(backoff.next(self.pacer.jitter()))
    }

    /// A single update is over the cap. Skips it by moving the offset one forward. Offset 0 is an unknown first id.
    fn skip_oversize(&self, offset: i64, backoff: &Backoff) -> (i64, Option<Duration>) {
        if offset == 0 {
            (self.log)("telegram: an update is over the size cap at offset 0, not skipped, waiting");
            return (offset, Some(BACKOFF_CAP));
        }
        let next = offset.saturating_add(1);
        if self.store.store(next).is_err() {
            (self.log)("telegram: the offset could not be saved, oversize update not skipped");
            return (offset, Some(backoff.next(self.pacer.jitter())));
        }
        (self.log)(&format!("telegram: update over the size cap skipped, offset {offset}"));
        (next, Some(backoff.next(self.pacer.jitter())))
    }

    /// Returns the next offset and false when an offset could not be saved. The unsaved update is not handled.
    fn handle_batch(&self, batch: &Batch, from: i64) -> (i64, bool) {
        let mut next = from; // no-mut: moves forward with each update
        for (f, inc) in batch.updates.iter().zip(&batch.incoming) {
            let after = f.update_id.saturating_add(1);
            if self.store.store(after).is_err() {
                (self.log)("telegram: the offset could not be saved, update not handled");
                return (next, false);
            }
            next = next.max(after);
            match classify(f, self.allowed.user_id, self.allowed.chat_id) {
                Verdict::Accept => {
                    self.handler.accepted(f.update_id);
                    self.handler.incoming(inc);
                }
                Verdict::Drop(why) => {
                    let sender = f.sender_id.map_or_else(|| "none".to_owned(), |s| s.to_string());
                    (self.log)(&format!("telegram: update {} dropped: {}, sender {sender}", f.update_id, why.as_str()));
                }
            }
        }
        (next, true)
    }

    fn after_error(&self, e: &TelegramError, backoff: &Backoff) -> Duration {
        match e {
            TelegramError::Api { code: 409, .. } => {
                (self.log)("telegram: another poller uses this bot, waiting");
                BACKOFF_CAP
            }
            TelegramError::Api { code: 429, retry_after, .. } => {
                (self.log)("telegram: rate limited, waiting");
                backoff
                    .next(self.pacer.jitter())
                    .max(Duration::from_secs(retry_after.unwrap_or(0)).min(RETRY_AFTER_CAP))
            }
            other => {
                (self.log)(&format!("telegram: getUpdates failed: {other}"));
                backoff.next(self.pacer.jitter())
            }
        }
    }

    /// Sleeps in steps of at most 200 ms and stops early when the stop flag is set.
    fn sleep(&self, total: Duration) {
        let mut left = total; // no-mut: counts down
        while !left.is_zero() && !self.stop.load(Ordering::Relaxed) {
            let step = left.min(STOP_STEP);
            self.pacer.sleep(step);
            left = left.saturating_sub(step);
        }
    }
}
