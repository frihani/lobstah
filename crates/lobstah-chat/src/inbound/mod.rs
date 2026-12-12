//! The inbound poll loop of one channel. It runs over `&mut dyn Inbound` and small traits, so a test drives it with
//! fakes and no real time. It holds no platform name and no platform type.
//!
//! No lock is held during a poll or a sleep. Each event is saved (its cursor) before the handler runs: a crash never
//! replays a handled event and never skips an unhandled one. A dropped or skipped item gets no reply.
//! The allowlist is the handler's `admit`: an event that is not admitted never reaches `handle`.
//! No log line holds text: ids, short reasons and fixed words only.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lobstah_delivery::{Batch, DeliveryError, InEvent, Inbound, SkipWhy};

use crate::sender::{BACKOFF_CAP, RETRY_AFTER_CAP, STOP_STEP};

mod admit;
mod intake;

pub use admit::Allow;
pub use intake::{Flows, Intake, Lines, LookupFailed};

#[cfg(test)]
mod admit_tests;
#[cfg(test)]
mod intake_tests;
#[cfg(test)]
mod tests;

/// The long poll wait, in seconds.
pub const POLL_WAIT_S: u32 = 25;

/// The cursor could not be read or written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorFault;

/// Where the cursor of this channel lives. The tool implements it over the database.
pub trait CursorStore {
    /// The saved cursor, or `None` when none is saved.
    ///
    /// # Errors
    /// Fails when the cursor cannot be read, or the saved text is not valid for the channel.
    fn load(&self) -> Result<Option<String>, CursorFault>;

    /// Saves `next`. The store never lowers its value.
    ///
    /// # Errors
    /// Fails when the cursor cannot be written.
    fn save(&self, next: &str) -> Result<(), CursorFault>;
}

/// The decision of the allowlist for one event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admit {
    /// The sender may use the bot.
    Accept,
    /// The event is dropped. The reason is a fixed text with no name and no message text.
    Drop(&'static str),
}

/// Decides on each event and gets each admitted one, in order, after its cursor is saved.
pub trait EventHandler {
    /// The allowlist. An event that is not `Accept` never reaches `handle`.
    fn admit(&self, event: &InEvent) -> Admit;
    /// An admitted event.
    fn handle(&self, event: &InEvent);
}

/// The clock and the jitter source, so a test needs no real time.
pub trait Pacer {
    /// Sleeps for `d`.
    fn sleep(&self, d: Duration);
    /// A number that changes on each call.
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

/// The loop of one channel.
pub struct PollLoop<'a> {
    /// The channel name. It starts each log line.
    pub name: &'a str,
    /// The reader of the channel.
    pub inbound: &'a mut dyn Inbound,
    /// The saved cursor.
    pub cursors: &'a dyn CursorStore,
    /// The allowlist and the use cases.
    pub handler: &'a dyn EventHandler,
    /// The clock and the jitter.
    pub pacer: &'a dyn Pacer,
    /// One fixed or id-only line at a time. Never message text.
    pub log: &'a dyn Fn(&str),
    /// Set to end the loop.
    pub stop: &'a AtomicBool,
    /// The first backoff step. Production uses one second.
    pub backoff_base: Duration,
}

impl PollLoop<'_> {
    /// Polls until the stop flag is set or the channel refuses its credentials.
    pub fn run(&mut self) {
        let Ok(start) = self.cursors.load() else {
            self.say("the stored cursor could not be read, polling stopped");
            return;
        };
        let mut cursor = start; // no-mut: moves forward with each batch
        let backoff = Backoff { base: self.backoff_base, failures: Cell::new(0) };
        while !self.stop.load(Ordering::Relaxed) {
            let polled = self.inbound.poll(cursor.as_deref(), POLL_WAIT_S);
            let wait = match polled {
                Ok(batch) => {
                    let (next, wait) = self.after_batch(&batch, cursor.as_deref(), &backoff);
                    cursor = next;
                    wait
                }
                Err(DeliveryError::Auth) => {
                    self.say("the channel refused its credentials, polling stopped");
                    return;
                }
                Err(e) => Some(self.after_error(&e, &backoff)),
            };
            if let Some(d) = wait {
                self.sleep(d);
            }
        }
    }

    fn say(&self, what: &str) {
        (self.log)(&format!("{}: {what}", self.name));
    }

    /// The new cursor and the wait after a batch.
    fn after_batch(&self, batch: &Batch, from: Option<&str>, backoff: &Backoff) -> (Option<String>, Option<Duration>) {
        if batch.skipped.iter().any(|s| s.why == SkipWhy::TooLarge) {
            return self.oversize(batch, from, backoff);
        }
        let malformed = batch.skipped.iter().filter(|s| s.why == SkipWhy::Malformed).count();
        let (next, saved) = self.handle_batch(batch, from);
        if malformed > 0 {
            self.say(&format!("{malformed} update items skipped, no usable id"));
        }
        if saved && malformed == 0 {
            backoff.reset();
            return (next, None);
        }
        (next, Some(backoff.next(self.pacer.jitter())))
    }

    /// One item is over the size cap. It is skipped only when the batch names the cursor past it.
    fn oversize(&self, batch: &Batch, from: Option<&str>, backoff: &Backoff) -> (Option<String>, Option<Duration>) {
        let kept = from.map(str::to_owned);
        let Some(next) = &batch.next_cursor else {
            self.say("an update is over the size cap and the cursor cannot move, not skipped, waiting");
            return (kept, Some(BACKOFF_CAP));
        };
        if self.cursors.save(next).is_err() {
            self.say("the cursor could not be saved, oversize update not skipped");
            return (kept, Some(backoff.next(self.pacer.jitter())));
        }
        let key = batch.skipped.iter().find(|s| s.why == SkipWhy::TooLarge).map_or("", |s| s.key.as_str());
        self.say(&format!("update over the size cap skipped, key {key}"));
        (Some(next.clone()), Some(backoff.next(self.pacer.jitter())))
    }

    /// Returns the new cursor and false when a cursor could not be saved. The unsaved event is not handled.
    fn handle_batch(&self, batch: &Batch, from: Option<&str>) -> (Option<String>, bool) {
        let mut cur = from.map(str::to_owned); // no-mut: moves forward with each event
        for event in &batch.events {
            if let Some(after) = &event.after {
                if self.cursors.save(after).is_err() {
                    self.say("the cursor could not be saved, update not handled");
                    return (cur, false);
                }
                cur = Some(after.clone());
            }
            match self.handler.admit(event) {
                Admit::Accept => self.handler.handle(event),
                Admit::Drop(why) => {
                    let sender = event.from.as_ref().map_or("none", |u| u.as_str());
                    self.say(&format!("update {} dropped: {why}, sender {sender}", event.key));
                }
            }
        }
        match &batch.next_cursor {
            Some(next) if cur.as_ref() != Some(next) => {
                if self.cursors.save(next).is_err() {
                    self.say("the cursor could not be saved, skipped updates stay");
                    return (cur, false);
                }
                (Some(next.clone()), true)
            }
            _ => (cur, true),
        }
    }

    fn after_error(&self, e: &DeliveryError, backoff: &Backoff) -> Duration {
        match e {
            DeliveryError::Retry { after_ms } => {
                self.say("rate limited, waiting");
                let asked = Duration::from_millis(*after_ms).min(RETRY_AFTER_CAP);
                backoff.next(self.pacer.jitter()).max(asked)
            }
            DeliveryError::Rejected(_) => {
                self.say(&format!("the poll was refused, waiting: {e}"));
                BACKOFF_CAP
            }
            other => {
                self.say(&format!("poll failed: {other}"));
                backoff.next(self.pacer.jitter())
            }
        }
    }

    /// Sleeps in steps of at most `STOP_STEP` and stops early when the stop flag is set.
    fn sleep(&self, total: Duration) {
        let mut left = total; // no-mut: counts down
        while !left.is_zero() && !self.stop.load(Ordering::Relaxed) {
            let step = left.min(STOP_STEP);
            self.pacer.sleep(step);
            left = left.saturating_sub(step);
        }
    }
}
