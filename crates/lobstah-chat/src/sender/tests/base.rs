//! Order, first surface, backoff and the retry wait.

use std::time::Duration;

use lobstah_core::channel::Phase;
use lobstah_delivery::DeliveryError;

use super::fakes::*;

#[test]
fn rows_go_in_id_order_per_task_and_a_failing_task_does_not_block_another() {
    let s = Setup {
        script: vec![server_error()],
        ..setup(vec![row(1, "A", 1, "a1"), row(2, "A", 2, "a2"), row(3, "B", 3, "b1")])
    };
    let r = drive(s);
    let texts: Vec<String> = r.sends().into_iter().map(|(t, _, _)| t).collect();
    assert_eq!(texts, ["a1", "b1", "a1", "a2"]);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_task_with_no_surface_gets_one_named_from_its_title_before_the_first_send() {
    let r = drive(setup(vec![row(1, "A", 1, "hello")]));
    assert_eq!(r.methods()[..2], ["open_surface", "send"]);
    assert_eq!((r.calls[0].text.as_str(), r.calls[1].thread), ("T", 101));
    assert_eq!(r.store.surface_of("A").map(|s| s.title), Some("T".to_owned()));
}

#[test]
fn a_task_with_no_surface_gets_one_named_from_its_redacted_title() {
    let s = Setup { title: "fix Bearer abcdef0123456789abcdef", ..setup(vec![row(1, "A", 1, "hello")]) };
    let r = drive(s);
    assert!(!r.calls[0].text.contains("abcdef0123") && r.calls[0].text.contains("redacted"), "{:?}", r.calls[0]);
    assert!(!r.store.surface_of("A").unwrap().title.contains("abcdef0123"));
}

#[test]
fn a_title_is_cut_to_the_limit_and_an_over_long_row_is_one_rejected_send_and_dropped() {
    let long = "x".repeat(25);
    let s = Setup {
        script: vec![("send", Err(DeliveryError::Rejected("text too long".to_owned())))],
        title: "abcdefghijkl",
        max_title: 8,
        max_text: 10,
        ..setup(vec![row(1, "A", 1, &long)])
    };
    let r = drive(s);
    assert_eq!(r.calls[0].text, "abcdefgh");
    let sent: Vec<String> = r.sends().into_iter().map(|(t, _, _)| t).collect();
    assert_eq!(sent, [long]);
    assert_eq!(r.logs, ["fake: row 1 of task A dropped: rejected: text too long"]);
    assert_eq!(r.queued(), 0);
}

#[test]
fn backoff_doubles_from_one_second_to_sixty_and_naps_stay_within_200_ms() {
    let s = Setup {
        script: (0..8).map(|_| server_error()).collect(),
        surfaces: vec![("A", 5)],
        naps: 3000,
        ..setup(vec![row(1, "A", 1, "x")])
    };
    let r = drive(s);
    let gaps: Vec<i64> = r.times("send").windows(2).map(|w| w[1] - w[0]).collect();
    assert_eq!(gaps, [1000, 2000, 4000, 8000, 16000, 32000, 60000, 60000]);
    assert!(r.naps.iter().all(|n| *n <= Duration::from_millis(200)));
}

#[test]
fn a_retry_wait_is_honored_and_capped_at_one_hour() {
    for (asked, want) in [(300_000_u64, 300_000_i64), (99_999_000, 3_600_000), (0, 1000)] {
        let s = Setup {
            script: vec![("send", Err(DeliveryError::Retry { after_ms: asked }))],
            surfaces: vec![("A", 5)],
            naps: 30_000,
            ..setup(vec![row(1, "A", 1, "x")])
        };
        let t = drive(s).times("send");
        assert_eq!(t[1] - t[0], want, "{asked}");
    }
}

#[test]
fn a_store_that_cannot_be_read_backs_off_one_two_and_four_seconds() {
    let s = Setup { read_failures: 3, naps: 40, ..setup(vec![row(1, "A", 1, "x")]) };
    let r = drive(s);
    let steps = Duration::from_millis(200);
    assert!(r.naps[..35].iter().all(|n| *n == steps), "7 s in steps of 200 ms: {:?}", &r.naps[..35]);
    assert_eq!(r.logs.iter().filter(|l| *l == "fake: the outbox could not be read, waiting").count(), 3);
    assert_eq!(r.times("send").first(), Some(&8000));
}

#[test]
fn surface_rows_create_rename_close_and_reopen_with_one_call_each() {
    let rows = vec![
        surface_row(1, "A", Phase::Active, "Fix bug"),
        surface_row(2, "A", Phase::Done, "Fix bug"),
        surface_row(3, "A", Phase::Archived, "Fix bug"),
        surface_row(4, "A", Phase::Active, "Fix bug"),
    ];
    let r = drive(setup(rows));
    assert_eq!(r.methods(), ["open_surface", "retitle", "close", "retitle", "reopen"]);
    let titles: Vec<&str> =
        r.calls.iter().filter(|c| c.name == "open_surface" || c.name == "retitle").map(|c| c.text.as_str()).collect();
    assert_eq!(titles, ["Fix bug", "\u{2713} Fix bug", "Fix bug"]);
    let s = r.store.surface_of("A").unwrap();
    assert!(!s.closed);
    assert_eq!(s.title, "Fix bug");
}

#[test]
fn a_surface_row_that_matches_the_surface_makes_no_call() {
    let s = Setup { surfaces: vec![("A", 5)], ..setup(vec![surface_row(1, "A", Phase::Active, "T")]) };
    let r = drive(s);
    assert!(r.methods().is_empty());
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_close_that_changes_nothing_counts_as_done() {
    let s = Setup {
        script: vec![("close", Err(DeliveryError::Unchanged))],
        surfaces: vec![("A", 5)],
        ..setup(vec![surface_row(1, "A", Phase::Archived, "T")])
    };
    let r = drive(s);
    assert!(r.store.surface_of("A").unwrap().closed);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_title_with_a_secret_names_the_surface_redacted() {
    let r = drive(setup(vec![surface_row(1, "A", Phase::Active, "fix Bearer abcdef0123456789abcdef")]));
    assert!(!r.calls[0].text.contains("abcdef0123") && r.calls[0].text.contains("redacted"));
}
