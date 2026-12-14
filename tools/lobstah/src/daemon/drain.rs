//! Counts requests in flight so shutdown can wait for them, with a limit.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How long shutdown waits for requests in flight. `restart` waits 15 s for the exit.
pub(super) const DRAIN_LIMIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Count {
    active: Mutex<usize>,
    idle: Condvar,
}

impl Count {
    fn lock(&self) -> MutexGuard<'_, usize> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The shared count of requests between "read" and "reply written".
#[derive(Clone, Default)]
pub(super) struct Inflight(Arc<Count>);

/// Holds one request in the count. Dropping it, also on a panic, releases it.
pub(super) struct Guard(Arc<Count>);

impl Inflight {
    /// Counts one request until the guard drops.
    pub(super) fn enter(&self) -> Guard {
        *self.0.lock() += 1;
        Guard(Arc::clone(&self.0))
    }

    /// Waits until no request is in flight or `limit` passes. Returns true when the count reached zero.
    pub(super) fn wait(&self, limit: Duration) -> bool {
        let held = self.0.lock();
        match self.0.idle.wait_timeout_while(held, limit, |n| *n > 0) {
            Ok((_, timeout)) => !timeout.timed_out(),
            Err(poisoned) => !poisoned.into_inner().1.timed_out(),
        }
    }

    #[cfg(test)]
    pub(super) fn active(&self) -> usize {
        *self.0.lock()
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // no-mut: the guard of the count is changed in place
        let mut n = self.0.lock();
        *n = n.saturating_sub(1);
        if *n == 0 {
            self.0.idle.notify_all();
        }
    }
}

#[cfg(test)]
mod tests;
