//! The poll loop with fakes. The clock is a counter, so no test waits.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;

struct Script {
    replies: RefCell<VecDeque<Result<Envelope, TelegramError>>>,
    offsets: RefCell<Vec<i64>>,
    limits: RefCell<Vec<i64>>,
    stop: &'static AtomicBool,
}

impl BotTransport for &Script {
    fn call(&self, method: &str, body: &Value, timeout: Duration) -> Result<Envelope, TelegramError> {
        assert_eq!(method, "getUpdates");
        assert_eq!(timeout, GET_UPDATES_TIMEOUT);
        assert_eq!(body["timeout"], 25);
        assert_eq!(body["allowed_updates"], json!(["message", "callback_query"]));
        self.offsets.borrow_mut().push(body["offset"].as_i64().unwrap());
        self.limits.borrow_mut().push(body["limit"].as_i64().unwrap());
        let next = self.replies.borrow_mut().pop_front();
        next.unwrap_or_else(|| {
            self.stop.store(true, Ordering::SeqCst);
            Err(TelegramError::Unreachable)
        })
    }
}

struct Mem(Cell<i64>);

impl OffsetStore for Mem {
    fn load(&self) -> Result<i64, OffsetError> {
        Ok(self.0.get())
    }
    fn store(&self, next: i64) -> Result<(), OffsetError> {
        self.0.set(self.0.get().max(next));
        Ok(())
    }
}

/// Fails the write with the number `fail_at` (counted from 1). A failed write stores nothing.
struct Flaky<'a> {
    inner: &'a Mem,
    writes: Cell<usize>,
    fail_at: usize,
}

impl OffsetStore for Flaky<'_> {
    fn load(&self) -> Result<i64, OffsetError> {
        self.inner.load()
    }
    fn store(&self, next: i64) -> Result<(), OffsetError> {
        self.writes.set(self.writes.get() + 1);
        if self.writes.get() == self.fail_at { Err(OffsetError) } else { self.inner.store(next) }
    }
}

struct Seen<'a> {
    store: &'a Mem,
    log: RefCell<Vec<(i64, i64)>>,
    /// The ids of the updates that reached `incoming`.
    reached: RefCell<Vec<i64>>,
}

impl UpdateHandler for Seen<'_> {
    fn accepted(&self, id: i64) {
        self.log.borrow_mut().push((id, self.store.0.get()));
    }
    fn incoming(&self, update: &Incoming) {
        self.reached.borrow_mut().push(update.facts.update_id);
    }
}

#[derive(Default)]
struct Clock {
    /// `Some` for a sleep step, `None` for a jitter call: it marks the start of a new wait.
    events: RefCell<Vec<Option<Duration>>>,
    stop_after_first: Option<&'static AtomicBool>,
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

fn ok(result: &Value) -> Envelope {
    Envelope { ok: true, result: Some(result.clone()), error_code: None, description: None, retry_after: None }
}

fn api(code: i64, retry_after: Option<u64>) -> Envelope {
    Envelope { ok: false, result: None, error_code: Some(code), description: None, retry_after }
}

fn msg(id: i64, user: i64, chat: i64) -> Value {
    json!({"update_id": id, "message": {"text": "TEXT", "from": {"id": user}, "chat": {"id": chat}}})
}

struct Run {
    offsets: Vec<i64>,
    limits: Vec<i64>,
    handled: Vec<(i64, i64)>,
    reached: Vec<i64>,
    events: Vec<Option<Duration>>,
    logs: Vec<String>,
    stored: i64,
}

fn run(start: i64, replies: Vec<Envelope>, early_stop: bool) -> Run {
    run_with(start, replies.into_iter().map(Ok).collect(), early_stop, usize::MAX)
}

fn run_with(start: i64, replies: Vec<Result<Envelope, TelegramError>>, early_stop: bool, fail_at: usize) -> Run {
    let stop: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
    let script =
        Script { replies: RefCell::new(replies.into()), offsets: RefCell::default(), limits: RefCell::default(), stop };
    let client = BotClient::new(&script);
    let store = Mem(Cell::new(start));
    let flaky = Flaky { inner: &store, writes: Cell::new(0), fail_at };
    let seen = Seen { store: &store, log: RefCell::default(), reached: RefCell::default() };
    let clock = Clock { stop_after_first: early_stop.then_some(stop), ..Clock::default() };
    let logs = RefCell::new(Vec::new());
    let log = |l: &str| logs.borrow_mut().push(l.to_owned());
    let poller = Poller {
        client: &client,
        store: &flaky,
        handler: &seen,
        pacer: &clock,
        log: &log,
        stop,
        allowed: Allowed { user_id: 11, chat_id: 22 },
        backoff_base: Duration::from_secs(1),
    };
    poller.run();
    Run {
        offsets: script.offsets.into_inner(),
        limits: script.limits.into_inner(),
        handled: seen.log.into_inner(),
        reached: seen.reached.into_inner(),
        events: clock.events.into_inner(),
        logs: logs.into_inner(),
        stored: store.0.get(),
    }
}

/// The seconds of each wait. A jitter call starts a wait. The 200 ms steps of a wait are summed.
fn waits(events: &[Option<Duration>]) -> Vec<u64> {
    events.split(Option::is_none).skip(1).map(|steps| steps.iter().flatten().sum::<Duration>().as_secs()).collect()
}

fn total(events: &[Option<Duration>]) -> Duration {
    events.iter().flatten().sum()
}

#[test]
fn backoff_doubles_to_the_cap_and_resets_on_success() {
    // no-mut: the last replies are appended
    let mut replies: Vec<_> = (0..8).map(|_| api(500, None)).collect();
    replies.push(ok(&json!([])));
    replies.extend((0..2).map(|_| api(500, None)));
    let r = run(0, replies, false);
    assert_eq!(waits(&r.events), vec![1, 2, 4, 8, 16, 32, 60, 60, 1, 2, 0]); // the last wait is cut by the stop the fake sets
}

#[test]
fn a_429_waits_at_least_retry_after() {
    let r = run(0, vec![api(429, Some(7))], false);
    assert_eq!(total(&r.events), Duration::from_secs(7));
}

#[test]
fn a_rejected_token_stops_the_loop_with_one_line() {
    let r = run(0, vec![api(401, None), ok(&json!([msg(1, 11, 22)]))], false);
    assert_eq!(r.offsets, vec![0]);
    assert!(r.handled.is_empty());
    assert_eq!(r.logs, vec!["telegram: token rejected by Telegram, polling stopped"]);
}

#[test]
fn a_conflict_logs_one_line_and_waits_the_cap() {
    let r = run(0, vec![api(409, None)], false);
    assert_eq!(total(&r.events), BACKOFF_CAP);
    assert_eq!(r.logs.iter().filter(|l| l.contains("another poller")).count(), 1);
}

#[test]
fn the_stop_flag_ends_a_sleep_within_one_step() {
    let r = run(0, vec![api(500, None)], true);
    assert_eq!(total(&r.events), STOP_STEP);
    assert_eq!(r.offsets.len(), 1);
}

#[test]
fn an_empty_batch_loops_with_the_same_offset() {
    let r = run(41, vec![ok(&json!([])), ok(&json!([]))], false);
    assert_eq!(&r.offsets[..3], &[41, 41, 41]);
    assert_eq!(r.stored, 41);
}

#[test]
fn an_unreadable_store_stops_the_loop() {
    struct Bad;
    impl OffsetStore for Bad {
        fn load(&self) -> Result<i64, OffsetError> {
            Err(OffsetError)
        }
        fn store(&self, _: i64) -> Result<(), OffsetError> {
            Err(OffsetError)
        }
    }
    let stop = AtomicBool::new(false);
    let script = Script {
        replies: RefCell::default(),
        offsets: RefCell::default(),
        limits: RefCell::default(),
        stop: Box::leak(Box::new(AtomicBool::new(false))),
    };
    let client = BotClient::new(&script);
    let seen = Seen { store: &Mem(Cell::new(0)), log: RefCell::default(), reached: RefCell::default() };
    let logs = RefCell::new(Vec::new());
    let log = |l: &str| logs.borrow_mut().push(l.to_owned());
    let poller = Poller {
        client: &client,
        store: &Bad,
        handler: &seen,
        pacer: &Clock::default(),
        log: &log,
        stop: &stop,
        allowed: Allowed { user_id: 11, chat_id: 22 },
        backoff_base: Duration::from_secs(1),
    };
    poller.run();
    assert!(script.offsets.borrow().is_empty());
    assert_eq!(logs.borrow().len(), 1);
}

fn too_large() -> Result<Envelope, TelegramError> {
    Err(TelegramError::TooLarge)
}

#[test]
fn updates_are_stored_before_the_handler_in_order() {
    let r = run(0, vec![ok(&json!([msg(1, 11, 22), msg(2, 11, 22)]))], false);
    assert_eq!(r.handled, vec![(1, 2), (2, 3)]);
    assert_eq!(r.stored, 3);
}

#[test]
fn a_dropped_update_advances_the_offset_and_skips_the_handler() {
    let float = json!({"update_id": 3, "message": {"from": {"id": 1.5}, "chat": {"id": 22}}});
    let r = run(0, vec![ok(&json!([msg(1, 99, 22), msg(2, 11, 22), float]))], false);
    assert_eq!(r.handled, vec![(2, 3)]);
    assert_eq!(r.reached, vec![2]);
    assert_eq!(r.stored, 4);
    assert_eq!(r.logs.iter().filter(|l| l.contains("dropped")).count(), 2);
}

#[test]
fn a_failed_second_write_stops_the_batch_and_waits() {
    let replies = vec![Ok(ok(&json!([msg(1, 11, 22), msg(2, 11, 22)])))];
    let r = run_with(0, replies, false, 2);
    assert_eq!(r.handled, vec![(1, 2)]);
    assert_eq!(r.offsets, vec![0, 2]);
    assert!(total(&r.events) >= Duration::from_millis(750));
    assert!(r.logs.iter().any(|l| l.contains("not handled")));
}

#[test]
fn an_item_without_an_integer_id_is_logged_and_waited_on() {
    let r = run(0, vec![ok(&json!([{"update_id": "7"}]))], false);
    assert!(r.handled.is_empty());
    assert!(total(&r.events) >= Duration::from_millis(750));
    assert_eq!(
        r.logs.iter().filter(|l| l.as_str() == "telegram: 1 update items skipped, no integer update_id").count(),
        1
    );
}

#[test]
fn the_body_carries_the_limit() {
    let r = run(0, vec![ok(&json!([]))], false);
    assert_eq!(r.limits[0], 10);
    assert_eq!(i64::from(UPDATES_LIMIT), 10);
}

#[test]
fn an_over_cap_batch_falls_back_to_limit_one() {
    let r = run_with(5, vec![too_large(), Ok(ok(&json!([msg(5, 11, 22)])))], false, usize::MAX);
    assert_eq!(&r.limits[..3], &[10, 1, 10]);
    assert_eq!(&r.offsets[..3], &[5, 5, 6]);
    assert_eq!(r.handled, vec![(5, 6)]);
}

#[test]
fn an_over_cap_single_update_is_skipped_with_one_log_line() {
    let r = run_with(7, vec![too_large(), too_large(), Ok(ok(&json!([])))], false, usize::MAX);
    assert_eq!(&r.limits[..3], &[10, 1, 10]);
    assert_eq!(&r.offsets[..3], &[7, 7, 8]);
    assert_eq!(r.stored, 8);
    assert_eq!(
        r.logs.iter().filter(|l| l.as_str() == "telegram: update over the size cap skipped, offset 7").count(),
        1
    );
    // Stricter than T2: a skip is now followed by one backoff step, so a run of oversize updates cannot spin.
    assert!(total(&r.events) >= Duration::from_millis(750));
    assert!(total(&r.events) <= Duration::from_secs(1));
}

#[test]
fn an_over_cap_update_at_offset_zero_backs_off_and_is_not_skipped() {
    let r = run_with(0, vec![too_large(), too_large()], false, usize::MAX);
    assert_eq!(&r.offsets[..3], &[0, 0, 0]);
    assert_eq!(r.stored, 0);
    assert_eq!(total(&r.events), BACKOFF_CAP);
    assert!(r.logs.iter().all(|l| !l.contains("size cap skipped")));
    assert_eq!(r.logs.iter().filter(|l| l.contains("offset 0, not skipped")).count(), 1);
}

#[test]
fn a_429_wait_is_capped() {
    let r = run(0, vec![api(429, Some(u64::MAX))], false);
    assert_eq!(total(&r.events), RETRY_AFTER_CAP);
}

struct Bodies(RefCell<Vec<Value>>);

impl BotTransport for &Bodies {
    fn call(&self, method: &str, body: &Value, _: Duration) -> Result<Envelope, TelegramError> {
        assert_eq!(method, "sendMessage");
        self.0.borrow_mut().push(body.clone());
        Ok(ok(&json!({"message_id": 5})))
    }
}

#[test]
fn a_general_reply_has_no_thread_id_and_a_topic_reply_has_one() {
    let seen = Bodies(RefCell::new(Vec::new()));
    let client = BotClient::new(&seen);
    let text = lobstah_core::telegram::Outgoing::new("fixed");
    client.send_message(22, 0, &text, true).unwrap();
    client.send_message(22, 7, &text, true).unwrap();
    let bodies = seen.0.borrow();
    assert!(bodies[0].get("message_thread_id").is_none());
    assert_eq!(bodies[1]["message_thread_id"], 7);
}
