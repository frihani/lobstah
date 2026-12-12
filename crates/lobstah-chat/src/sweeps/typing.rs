//! The typing indicator sweep. It runs inside the send thread's rest steps, so there is no timer thread.
//! It never writes the store and never queues a row. A failure is ignored. No log line, no text.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::typing::{PASS_MAX, batch_len, next_pass, pass_due, quiet_until};
use lobstah_delivery::{Channel, DeliveryError, SurfaceRef};
use lobstah_tasks::{AppError, ChannelSurfaces};

use super::Usable;

/// The one store read of the sweep. Any `ChannelSurfaces` implements it.
pub trait WorkingStore: Send + Sync {
    /// The places of the open surfaces whose task shows the typing indicator, at most `limit`.
    ///
    /// # Errors
    /// Fails with [`AppError::Storage`].
    fn working(&self, channel: &ChannelName, limit: usize) -> Result<Vec<SurfaceRef>, AppError>;
}

impl<T: ChannelSurfaces> WorkingStore for T {
    fn working(&self, channel: &ChannelName, limit: usize) -> Result<Vec<SurfaceRef>, AppError> {
        self.surfaces_working(channel, limit)
    }
}

pub struct Typing {
    store: Arc<dyn WorkingStore>,
    channel: Arc<dyn Channel>,
    usable: Usable,
    next_at: AtomicI64,
    quiet_until: AtomicI64,
    /// The places of the current pass that have no call yet.
    pending: Mutex<Vec<SurfaceRef>>,
}

impl Typing {
    #[must_use]
    pub fn new(store: Arc<dyn WorkingStore>, channel: Arc<dyn Channel>, usable: Usable) -> Self {
        Self {
            store,
            channel,
            usable,
            next_at: AtomicI64::new(0),
            quiet_until: AtomicI64::new(0),
            pending: Mutex::new(Vec::new()),
        }
    }

    /// One tick: at most one store read (at the start of a pass) and at most two calls. No lock is held on a call.
    pub fn tick(&self, now: i64) {
        let batch: Vec<SurfaceRef> = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner); // no-mut: refilled and drained
            if pending.is_empty() {
                if !pass_due(now, self.next_at.load(Ordering::Relaxed), self.quiet_until.load(Ordering::Relaxed)) {
                    return;
                }
                self.next_at.store(next_pass(now), Ordering::Relaxed);
                match self.store.working(&self.channel.name(), PASS_MAX) {
                    Ok(rows) => *pending = rows.into_iter().filter(|s| (self.usable)(s)).collect(),
                    Err(_) => return,
                }
            }
            let n = batch_len(pending.len());
            pending.drain(..n).collect()
        };
        for at in batch {
            if let Err(DeliveryError::Retry { after_ms }) = self.channel.typing(&at) {
                self.quiet_until.store(quiet_until(now, after_ms / 1000), Ordering::Relaxed);
                self.pending.lock().unwrap_or_else(PoisonError::into_inner).clear();
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::super::fake::{Fake, Log, at, lock};
    use super::*;

    struct Store {
        log: Log,
        reads: Mutex<VecDeque<Result<Vec<SurfaceRef>, AppError>>>,
    }

    impl WorkingStore for Store {
        fn working(&self, channel: &ChannelName, limit: usize) -> Result<Vec<SurfaceRef>, AppError> {
            lock(&self.log).push(format!("working {channel} {limit}"));
            lock(&self.reads).pop_front().unwrap_or(Ok(Vec::new()))
        }
    }

    fn all(_: &SurfaceRef) -> bool {
        true
    }

    fn not_nine(s: &SurfaceRef) -> bool {
        s.thread.as_str() != "9"
    }

    fn rig(reads: Vec<Result<Vec<SurfaceRef>, AppError>>, usable: Usable) -> (Arc<Typing>, Arc<Fake>, Log) {
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake::new(&log);
        let store = Arc::new(Store { log: Arc::clone(&log), reads: Mutex::new(reads.into()) });
        let channel = Arc::clone(&fake);
        (Arc::new(Typing::new(store, channel, usable)), fake, log)
    }

    fn three() -> Vec<Result<Vec<SurfaceRef>, AppError>> {
        vec![Ok(vec![at(1), at(2), at(3)])]
    }

    #[test]
    fn a_pass_reads_the_store_once_and_calls_two_at_a_time() {
        let (typing, _, log) = rig(three(), all);
        typing.tick(0);
        assert_eq!(*lock(&log), ["working fake 20", "typing 1", "typing 2"]);
        typing.tick(1);
        typing.tick(2);
        assert_eq!(lock(&log).len(), 4, "{:?}", lock(&log));
        assert_eq!(lock(&log)[3], "typing 3");
    }

    #[test]
    fn the_sweep_never_writes_the_store() {
        let (typing, _, log) = rig(three(), all);
        typing.tick(0);
        typing.tick(1);
        assert!(lock(&log).iter().all(|l| l.starts_with("working") || l.starts_with("typing")));
    }

    #[test]
    fn a_failure_is_ignored_with_no_pause() {
        let (typing, fake, log) = rig(three(), all);
        lock(&fake.typing).extend([Err(DeliveryError::Down("x".into())), Err(DeliveryError::Rejected("y".into()))]);
        typing.tick(0);
        typing.tick(1);
        assert_eq!(*lock(&log), ["working fake 20", "typing 1", "typing 2", "typing 3"]);
    }

    #[test]
    fn a_retry_pauses_the_sweep_and_drops_the_pass() {
        let (typing, fake, log) = rig(vec![Ok(vec![at(1), at(2)]), Ok(vec![at(1)])], all);
        lock(&fake.typing).push_back(Err(DeliveryError::Retry { after_ms: 7000 }));
        typing.tick(0);
        assert_eq!(*lock(&log), ["working fake 20", "typing 1"]);
        typing.tick(quiet_until(0, 7) - 1);
        assert_eq!(lock(&log).len(), 2);
        typing.tick(quiet_until(0, 7));
        assert_eq!(lock(&log)[2..], ["working fake 20", "typing 1"]);
    }

    #[test]
    fn a_place_the_channel_cannot_use_is_dropped_before_any_call() {
        let (typing, _, log) = rig(vec![Ok(vec![at(9), at(1)])], not_nine);
        typing.tick(0);
        assert_eq!(*lock(&log), ["working fake 20", "typing 1"]);
    }

    #[test]
    fn a_store_fault_ends_the_tick_with_no_call_and_the_next_pass_waits() {
        let (typing, _, log) = rig(vec![Err(AppError::Storage)], all);
        typing.tick(0);
        typing.tick(1);
        assert_eq!(*lock(&log), ["working fake 20"]);
    }

    #[test]
    fn no_lock_is_held_across_a_call() {
        let (typing, fake, log) = rig(three(), all);
        let held = Arc::clone(&typing);
        assert!(fake.probe.set(Box::new(move || held.pending.try_lock().is_ok())).is_ok());
        typing.tick(0);
        assert_eq!(lock(&log).len(), 3);
    }
}
