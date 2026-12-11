//! A scripted reader, a memory cursor store, a handler and a clock that counts instead of sleeping.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lobstah_delivery::{Batch, DeliveryError, InEvent, InKind, Inbound, SkipWhy, Skipped, UserRef};

use crate::inbound::{Admit, CursorFault, CursorStore, EventHandler, POLL_WAIT_S, Pacer, PollLoop};

pub(super) type Reply = Result<Batch, DeliveryError>;

/// Rejects what a real reader rejects: a cursor that is not a number, a cursor that goes back, a wrong wait.
pub(super) struct Script {
    pub replies: VecDeque<Reply>,
    pub cursors: Vec<Option<String>>,
    pub stop: &'static AtomicBool,
}

impl Inbound for Script {
    fn poll(&mut self, cursor: Option<&str>, wait_s: u32) -> Reply {
        assert_eq!(wait_s, POLL_WAIT_S);
        let number = match cursor.map(str::parse::<i64>) {
            Some(Err(_)) => return Err(DeliveryError::Rejected("the cursor is not a number".to_owned())),
            Some(Ok(n)) => n,
            None => 0,
        };
        let back = self.cursors.iter().flatten().filter_map(|c| c.parse::<i64>().ok()).any(|p| p > number);
        self.cursors.push(cursor.map(str::to_owned));
        if back {
            return Err(DeliveryError::Rejected("the cursor went back".to_owned()));
        }
        self.replies.pop_front().unwrap_or_else(|| {
            self.stop.store(true, Ordering::SeqCst);
            Err(DeliveryError::Down("script end".to_owned()))
        })
    }
}

pub(super) struct Mem(pub RefCell<Option<String>>);

impl Mem {
    pub fn get(&self) -> Option<String> {
        self.0.borrow().clone()
    }
}

impl CursorStore for Mem {
    fn load(&self) -> Result<Option<String>, CursorFault> {
        Ok(self.get())
    }
    fn save(&self, next: &str) -> Result<(), CursorFault> {
        let lower = self.get().and_then(|c| c.parse::<i64>().ok()) > next.parse::<i64>().ok();
        if !lower {
            *self.0.borrow_mut() = Some(next.to_owned());
        }
        Ok(())
    }
}

/// Fails the save with the number `fail_at` (counted from 1). A failed save stores nothing.
pub(super) struct Flaky<'a> {
    pub inner: &'a Mem,
    pub saves: RefCell<Vec<String>>,
    pub fail_at: usize,
}

impl CursorStore for Flaky<'_> {
    fn load(&self) -> Result<Option<String>, CursorFault> {
        self.inner.load()
    }
    fn save(&self, next: &str) -> Result<(), CursorFault> {
        self.saves.borrow_mut().push(next.to_owned());
        if self.saves.borrow().len() == self.fail_at { Err(CursorFault) } else { self.inner.save(next) }
    }
}

/// Admits the sender 11 and drops all others. It records each handled key with the cursor saved at that time.
pub(super) struct Seen<'a> {
    pub store: &'a Mem,
    pub handled: RefCell<Vec<(String, Option<String>)>>,
}

impl EventHandler for Seen<'_> {
    fn admit(&self, e: &InEvent) -> Admit {
        if e.from.as_ref().map(UserRef::as_str) == Some("11") {
            Admit::Accept
        } else {
            Admit::Drop("sender not allowed")
        }
    }
    fn handle(&self, e: &InEvent) {
        self.handled.borrow_mut().push((e.key.clone(), self.store.get()));
    }
}

#[derive(Default)]
pub(super) struct Clock {
    /// `Some` for a sleep step, `None` for a jitter call: it marks the start of a new wait.
    pub events: RefCell<Vec<Option<Duration>>>,
    pub stop_after_first: Option<&'static AtomicBool>,
}

impl Pacer for Clock {
    fn sleep(&self, d: Duration) {
        self.events.borrow_mut().push(Some(d));
        if let Some(f) = self.stop_after_first {
            f.store(true, Ordering::SeqCst);
        }
    }
    fn jitter(&self) -> u64 {
        self.events.borrow_mut().push(None);
        0
    }
}

pub(super) fn ev(id: i64, user: i64) -> InEvent {
    InEvent {
        key: id.to_string(),
        from: Some(UserRef::from_number(user)),
        bot: false,
        surface: None,
        kind: InKind::Edited,
        after: Some((id + 1).to_string()),
    }
}

pub(super) fn skip(key: &str, user: Option<i64>, why: SkipWhy) -> Skipped {
    Skipped { key: key.to_owned(), from: user.map(UserRef::from_number), why }
}

pub(super) fn batch(events: Vec<InEvent>, skipped: Vec<Skipped>, next: Option<&str>) -> Batch {
    Batch { events, skipped, next_cursor: next.map(str::to_owned) }
}

pub(super) struct Run {
    pub cursors: Vec<Option<String>>,
    pub handled: Vec<(String, Option<String>)>,
    pub saves: Vec<String>,
    pub events: Vec<Option<Duration>>,
    pub logs: Vec<String>,
    pub stored: Option<String>,
}

pub(super) fn run(start: Option<&str>, replies: Vec<Reply>, early_stop: bool) -> Run {
    run_with(start, replies, early_stop, usize::MAX)
}

pub(super) fn run_with(start: Option<&str>, replies: Vec<Reply>, early_stop: bool, fail_at: usize) -> Run {
    let stop: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
    let mut script = Script { replies: replies.into(), cursors: Vec::new(), stop }; // no-mut: the loop polls it
    let store = Mem(RefCell::new(start.map(str::to_owned)));
    let flaky = Flaky { inner: &store, saves: RefCell::default(), fail_at };
    let seen = Seen { store: &store, handled: RefCell::default() };
    let clock = Clock { stop_after_first: early_stop.then_some(stop), ..Clock::default() };
    let logs = RefCell::new(Vec::new());
    let log = |l: &str| logs.borrow_mut().push(l.to_owned());
    PollLoop {
        name: "fake",
        inbound: &mut script,
        cursors: &flaky,
        handler: &seen,
        pacer: &clock,
        log: &log,
        stop,
        backoff_base: Duration::from_secs(1),
    }
    .run();
    Run {
        cursors: script.cursors,
        handled: seen.handled.into_inner(),
        saves: flaky.saves.into_inner(),
        events: clock.events.into_inner(),
        logs: logs.into_inner(),
        stored: store.get(),
    }
}

/// The seconds of each wait. A jitter call starts a wait. The steps of a wait are summed.
pub(super) fn waits(events: &[Option<Duration>]) -> Vec<u64> {
    events.split(Option::is_none).skip(1).map(|steps| steps.iter().flatten().sum::<Duration>().as_secs()).collect()
}

pub(super) fn total(events: &[Option<Duration>]) -> Duration {
    events.iter().flatten().sum()
}
