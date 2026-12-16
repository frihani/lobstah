//! A gone surface is replaced at most once per attempt and once per minute. A farewell never creates a surface.

use lobstah_core::channel::Phase;
use lobstah_delivery::DeliveryError;

use super::fakes::*;
use crate::sender::{OutRow, RECREATE_GAP_MS, RowKind};

fn sent_ok() -> Scripted {
    ("send", Ok(()))
}

fn edit_gone() -> Scripted {
    ("retitle", Err(DeliveryError::Gone))
}

#[test]
fn two_gone_replies_in_a_row_make_one_surface_and_drop_the_message() {
    let s = Setup {
        script: vec![gone(), gone()],
        surfaces: vec![("A", 5)],
        ..setup(vec![row(1, "A", 1, "c1"), row(2, "A", 1, "c2"), row(3, "A", 3, "next")])
    };
    let r = drive(s);
    assert_eq!(r.creates(), 1);
    let sent: Vec<(String, i64)> = r.sends().into_iter().map(|(t, th, _)| (t, th)).collect();
    assert_eq!(sent, [("c1".to_owned(), 5), ("c1".to_owned(), 101), ("next".to_owned(), 101)]);
    assert_eq!(r.queued(), 0);
    assert_eq!(r.logs, ["fake: row 1 of task A dropped: surface gone again"]);
}

#[test]
fn a_replacement_that_was_never_confirmed_is_not_replaced() {
    let s = Setup {
        script: vec![gone(), gone(), gone()],
        surfaces: vec![("A", 5)],
        ..setup(vec![row(1, "A", 1, "m1"), row(2, "A", 2, "m2")])
    };
    let r = drive(s);
    assert_eq!(r.creates(), 1);
    assert_eq!(r.logs.len(), 2);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_gone_surface_made_in_the_same_attempt_is_not_replaced() {
    let r = drive(Setup { script: vec![gone()], ..setup(vec![row(1, "A", 1, "m1")]) });
    assert_eq!((r.creates(), r.sends().len(), r.queued()), (1, 1, 0));
}

#[test]
fn a_gone_retitle_and_a_gone_flip_make_one_surface() {
    let s = Setup {
        script: vec![edit_gone(), ("close", Err(DeliveryError::Gone))],
        surfaces: vec![("A", 5)],
        ..setup(vec![surface_row(1, "A", Phase::Archived, "New")])
    };
    let r = drive(s);
    assert_eq!(r.creates(), 1);
    assert_eq!(r.methods(), ["retitle", "open_surface", "close"]);
    assert_eq!(r.queued(), 0);
    assert_eq!(r.store.surface_of("A").unwrap().surface, at(101));
    assert_eq!(r.logs, ["fake: row 1 of task A dropped: surface gone again"]);
}

/// A gone reply, a confirmed send to the replacement, then `fails` server errors for the next row and a gone reply.
fn later_gone(fails: usize) -> Run {
    let mut script = vec![gone(), sent_ok()]; // no-mut: extended below
    script.extend((0..fails).map(|_| server_error()));
    script.push(gone());
    let rows = vec![row(1, "A", 1, "m1"), row(2, "A", 2, "m2")];
    drive(Setup { script, surfaces: vec![("A", 5)], naps: 3000, ..setup(rows) })
}

#[test]
fn a_later_gone_signal_after_a_confirmed_send_makes_one_more_surface() {
    let r = later_gone(6);
    assert_eq!(r.creates(), 2);
    assert_eq!(r.store.surface_of("A").unwrap().surface, at(102));
    assert_eq!(r.queued(), 0);
}

#[test]
fn the_create_interval_holds_at_sixty_seconds() {
    let r = later_gone(2);
    assert_eq!(r.creates(), 1, "a gone surface 3 s after its replacement is not replaced");
    assert!(r.logs.iter().any(|l| l == "fake: row 2 of task A dropped: surface gone, no new one yet"));
    let t = later_gone(6).times("open_surface");
    assert!(t[1] - t[0] >= RECREATE_GAP_MS, "{t:?}");
}

fn farewell_row(step: u32) -> OutRow {
    OutRow { kind: RowKind::Farewell, place: Some(at(7)), step, ..row(1, "", 1, "Fix Bearer abcdef0123456789abcdef") }
}

#[test]
fn a_farewell_says_it_retitles_with_the_wastebasket_and_closes_and_never_deletes() {
    let r = drive(setup(vec![farewell_row(0)]));
    assert_eq!(r.methods(), ["send", "retitle", "close"]);
    assert_eq!(r.sends(), [("This task was deleted.".to_owned(), 7, true)]);
    assert_eq!(r.calls[1].text, "\u{1F5D1} Fix Bearer [redacted]");
    assert_eq!((r.calls[1].thread, r.calls[2].thread), (7, 7));
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_farewell_to_a_gone_surface_drops_quietly_and_makes_no_surface() {
    for method in ["send", "retitle", "close"] {
        let r = drive(Setup { script: vec![(method, Err(DeliveryError::Gone))], ..setup(vec![farewell_row(0)]) });
        assert_eq!(r.creates(), 0, "{method}");
        assert_eq!(r.queued(), 0, "{method}");
    }
}

#[test]
fn a_farewell_resumes_after_the_calls_that_are_done_and_a_refused_message_does_not_stop_it() {
    let r = drive(setup(vec![farewell_row(1)]));
    assert_eq!(r.methods(), ["retitle", "close"]);
    let refused = vec![("send", Err(DeliveryError::Rejected("Bot API code 400".to_owned())))];
    let r = drive(Setup { script: refused, ..setup(vec![farewell_row(0)]) });
    assert_eq!(r.methods(), ["send", "retitle", "close"]);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_farewell_deletes_the_surface_only_when_the_close_is_refused() {
    let script = vec![("close", Err(DeliveryError::Rejected("Bot API code 400".to_owned())))];
    let r = drive(Setup { script, ..setup(vec![farewell_row(0)]) });
    assert_eq!(r.methods(), ["send", "retitle", "close", "delete"]);
    assert_eq!((r.calls[3].thread, r.queued(), r.creates()), (7, 0, 0));
}

#[test]
fn a_failed_farewell_call_retries_and_keeps_its_step() {
    let script = vec![("retitle", Err(DeliveryError::Down("Bot API code 500".to_owned())))];
    let r = drive(Setup { script, ..setup(vec![farewell_row(0)]) });
    assert_eq!(r.methods(), ["send", "retitle", "retitle", "close"]);
    assert_eq!(r.queued(), 0);
}

/// A reopen drops the tick first, so the retitle meets the gone surface. An archived task is closed, a done one is not.
#[test]
fn reopening_a_gone_surface_makes_one_new_surface_and_says_so() {
    for (closed, what) in [(true, "archived"), (false, "done")] {
        let s = Setup {
            script: vec![edit_gone()],
            surfaces: vec![("A", 5)],
            closed,
            surface_title: "\u{2713} T",
            ..setup(vec![surface_row(1, "A", Phase::Active, "T")])
        };
        let r = drive(s);
        let said = NOTICE;
        assert_eq!(r.sends(), [(said.to_owned(), 101, true)], "{what}");
        assert_eq!(r.methods(), ["retitle", "open_surface", "send"], "{what}");
        assert_eq!(r.queued(), 0, "{what}");
    }
}

#[test]
fn a_rename_of_a_done_surface_that_is_gone_makes_a_surface_and_says_nothing() {
    let s = Setup {
        script: vec![edit_gone()],
        surfaces: vec![("A", 5)],
        surface_title: "\u{2713} T",
        ..setup(vec![surface_row(1, "A", Phase::Done, "U")])
    };
    let r = drive(s);
    assert_eq!((r.creates(), r.sends().len(), r.queued()), (1, 0, 0));
}

#[test]
fn an_untrusted_replacement_is_replaced_by_a_surface_trigger_after_a_minute_and_by_text_never() {
    let trigger = |start_ms| Setup {
        script: vec![edit_gone()],
        surfaces: vec![("A", 5)],
        ok_at: -1,
        start_ms,
        ..setup(vec![surface_row(1, "A", Phase::Active, "U")])
    };
    let r = drive(trigger(61_000));
    assert_eq!((r.creates(), r.queued()), (1, 0));
    let r = drive(trigger(30_000));
    assert_eq!((r.creates(), r.queued()), (0, 0));
    assert_eq!(r.logs, ["fake: row 1 of task A dropped: surface gone, no new one yet"]);
    let text = Setup {
        script: vec![gone()],
        surfaces: vec![("A", 5)],
        ok_at: -1,
        start_ms: 61_000,
        ..setup(vec![row(1, "A", 1, "m")])
    };
    let r = drive(text);
    assert_eq!((r.creates(), r.queued()), (0, 0));
    assert_eq!(r.logs, ["fake: row 1 of task A dropped: surface gone, no new one yet"]);
}
