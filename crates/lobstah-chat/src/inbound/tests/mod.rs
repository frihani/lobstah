//! The poll loop over fakes: no network, no real time. Each test asserts the order and the count of calls.

mod fakes;

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use lobstah_delivery::{DeliveryError as D, SkipWhy};

use super::{CursorFault, CursorStore, PollLoop};
use crate::sender::{BACKOFF_CAP, RETRY_AFTER_CAP, STOP_STEP};
use fakes::{Clock, Mem, Script, Seen, batch, ev, run, run_with, skip, total, waits};

fn down() -> fakes::Reply {
    Err(D::Down("x".to_owned()))
}

#[test]
fn backoff_doubles_to_the_cap_and_resets_on_success() {
    let mut replies: Vec<_> = (0..8).map(|_| down()).collect(); // no-mut: the last replies are appended
    replies.push(Ok(batch(vec![], vec![], None)));
    replies.extend((0..2).map(|_| down()));
    let r = run(None, replies, false);
    assert_eq!(waits(&r.events), vec![1, 2, 4, 8, 16, 32, 60, 60, 1, 2, 0]); // the last wait is cut by the stop the fake sets
}

#[test]
fn a_retry_waits_at_least_the_time_it_asks() {
    let r = run(None, vec![Err(D::Retry { after_ms: 7000 })], false);
    assert_eq!(total(&r.events), Duration::from_secs(7));
    assert_eq!(r.logs.iter().filter(|l| l.as_str() == "fake: rate limited, waiting").count(), 1);
}

#[test]
fn a_retry_wait_is_capped() {
    let r = run(None, vec![Err(D::Retry { after_ms: u64::MAX })], false);
    assert_eq!(total(&r.events), RETRY_AFTER_CAP);
}

#[test]
fn refused_credentials_stop_the_loop_with_one_line() {
    let r = run(None, vec![Err(D::Auth), Ok(batch(vec![ev(1, 11)], vec![], Some("2")))], false);
    assert_eq!(r.cursors.len(), 1);
    assert!(r.handled.is_empty());
    assert_eq!(r.logs, vec!["fake: the channel refused its credentials, polling stopped"]);
}

#[test]
fn a_refused_poll_logs_one_line_and_waits_the_cap() {
    let r = run(None, vec![Err(D::Rejected("code 409".to_owned()))], false);
    assert_eq!(total(&r.events), BACKOFF_CAP);
    assert_eq!(r.logs.iter().filter(|l| l.contains("the poll was refused")).count(), 1);
}

#[test]
fn the_stop_flag_ends_a_sleep_within_one_step() {
    let r = run(None, vec![down()], true);
    assert_eq!(total(&r.events), STOP_STEP);
    assert_eq!(r.cursors.len(), 1);
}

#[test]
fn an_empty_batch_loops_with_the_same_cursor_and_saves_nothing() {
    let r = run(Some("41"), vec![Ok(batch(vec![], vec![], Some("41"))), Ok(batch(vec![], vec![], Some("41")))], false);
    assert_eq!(&r.cursors[..3], &[Some("41".to_owned()), Some("41".to_owned()), Some("41".to_owned())]);
    assert!(r.saves.is_empty());
    assert_eq!(r.stored.as_deref(), Some("41"));
}

#[test]
fn an_unreadable_store_stops_the_loop() {
    struct Bad;
    impl CursorStore for Bad {
        fn load(&self) -> Result<Option<String>, CursorFault> {
            Err(CursorFault)
        }
        fn save(&self, _: &str) -> Result<(), CursorFault> {
            Err(CursorFault)
        }
    }
    let stop: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
    let mut script = Script { replies: Default::default(), cursors: Vec::new(), stop }; // no-mut: the loop polls it
    let mem = Mem(RefCell::default());
    let seen = Seen { store: &mem, handled: RefCell::default() };
    let logs = RefCell::new(Vec::new());
    let log = |l: &str| logs.borrow_mut().push(l.to_owned());
    PollLoop {
        name: "fake",
        inbound: &mut script,
        cursors: &Bad,
        handler: &seen,
        pacer: &Clock::default(),
        log: &log,
        stop,
        backoff_base: Duration::from_secs(1),
    }
    .run();
    assert!(script.cursors.is_empty());
    assert_eq!(logs.borrow().len(), 1);
}

#[test]
fn events_are_saved_before_the_handler_in_order() {
    let r = run(None, vec![Ok(batch(vec![ev(1, 11), ev(2, 11)], vec![], Some("3")))], false);
    assert_eq!(r.handled, vec![("1".to_owned(), Some("2".to_owned())), ("2".to_owned(), Some("3".to_owned()))]);
    assert_eq!(r.saves, vec!["2", "3"]);
    assert_eq!(r.stored.as_deref(), Some("3"));
}

#[test]
fn a_dropped_event_advances_the_cursor_and_skips_the_handler() {
    let mut no_sender = ev(3, 0); // no-mut: the sender is removed
    no_sender.from = None;
    let r = run(None, vec![Ok(batch(vec![ev(1, 99), ev(2, 11), no_sender], vec![], Some("4")))], false);
    assert_eq!(r.handled, vec![("2".to_owned(), Some("3".to_owned()))]);
    assert_eq!(r.stored.as_deref(), Some("4"));
    assert_eq!(r.logs[0], "fake: update 1 dropped: sender not allowed, sender 99");
    assert_eq!(r.logs[1], "fake: update 3 dropped: sender not allowed, sender none");
    assert_eq!(r.logs.iter().filter(|l| l.contains("dropped")).count(), 2);
}

#[test]
fn a_batch_cursor_with_no_events_moves_the_cursor_and_logs_nothing() {
    let r = run(Some("5"), vec![Ok(batch(vec![], vec![], Some("7")))], false);
    assert!(r.handled.is_empty());
    assert_eq!(r.stored.as_deref(), Some("7"));
    assert!(!r.logs.iter().any(|l| l.contains("update")), "{:?}", r.logs);
    assert_eq!(total(&r.events), Duration::ZERO);
}

#[test]
fn a_failed_second_save_stops_the_batch_and_waits() {
    let r = run_with(None, vec![Ok(batch(vec![ev(1, 11), ev(2, 11)], vec![], Some("3")))], false, 2);
    assert_eq!(r.handled, vec![("1".to_owned(), Some("2".to_owned()))]);
    assert_eq!(r.cursors, vec![None, Some("2".to_owned())]);
    assert!(total(&r.events) >= Duration::from_millis(750));
    assert!(r.logs.iter().any(|l| l.contains("update not handled")));
}

#[test]
fn a_failed_save_of_the_batch_cursor_keeps_the_old_cursor_and_waits() {
    let r = run_with(Some("5"), vec![Ok(batch(vec![], vec![], Some("6")))], false, 1);
    assert_eq!(r.stored.as_deref(), Some("5"));
    assert_eq!(r.cursors[1].as_deref(), Some("5"));
    assert!(total(&r.events) >= Duration::from_millis(750));
}

#[test]
fn a_malformed_item_is_logged_and_waited_on() {
    let r = run(None, vec![Ok(batch(vec![], vec![skip("", None, SkipWhy::Malformed)], None))], false);
    assert!(r.handled.is_empty());
    assert!(total(&r.events) >= Duration::from_millis(750));
    assert_eq!(r.logs.iter().filter(|l| l.as_str() == "fake: 1 update items skipped, no usable id").count(), 1);
}

#[test]
fn an_oversize_item_is_skipped_with_one_log_line() {
    let big = vec![skip("7", None, SkipWhy::TooLarge)];
    let r = run(Some("7"), vec![Ok(batch(vec![], big, Some("8"))), Ok(batch(vec![], vec![], Some("8")))], false);
    assert_eq!(&r.cursors[..2], &[Some("7".to_owned()), Some("8".to_owned())]);
    assert_eq!(r.stored.as_deref(), Some("8"));
    assert_eq!(r.logs.iter().filter(|l| l.as_str() == "fake: update over the size cap skipped, key 7").count(), 1);
    // A skip is followed by one backoff step, so a run of oversize items cannot spin.
    assert!(total(&r.events) >= Duration::from_millis(750));
    assert!(total(&r.events) <= Duration::from_secs(1));
}

#[test]
fn an_oversize_item_at_a_cursor_that_cannot_move_backs_off_and_is_not_skipped() {
    let big = || Ok(batch(vec![], vec![skip("0", None, SkipWhy::TooLarge)], None));
    let r = run(None, vec![big()], false);
    assert_eq!(&r.cursors[..2], &[None, None]);
    assert!(r.saves.is_empty());
    assert_eq!(total(&r.events), BACKOFF_CAP);
    assert!(r.logs.iter().all(|l| !l.contains("size cap skipped")));
    assert_eq!(r.logs.iter().filter(|l| l.contains("cannot move, not skipped")).count(), 1);
}

#[test]
fn a_failed_save_of_an_oversize_skip_does_not_move_the_cursor() {
    let big = vec![skip("7", None, SkipWhy::TooLarge)];
    let r = run_with(Some("7"), vec![Ok(batch(vec![], big, Some("8")))], false, 1);
    assert_eq!(r.stored.as_deref(), Some("7"));
    assert_eq!(r.cursors[1].as_deref(), Some("7"));
    assert!(r.logs.iter().any(|l| l.contains("oversize update not skipped")));
}
