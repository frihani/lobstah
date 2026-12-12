//! The reopen card: the ported tests of the old tool file, on the neutral flow.

use lobstah_core::input::Route;
use lobstah_tasks::{AppError, CardRow, Sent};

use super::fake_menu::{at, card};
use super::fakes::FakeSide;
use super::fakes::name;
use crate::cards::reopen::{ReopenDecision, decide_reopen};
use crate::cards::*;

fn on() -> lobstah_core::channel::surface::MessageRef {
    at("chat-a", 5, 7, 90)
}

#[test]
fn button_zero_reopens_and_button_one_cancels() {
    let text = reopen_keyboard(&FakeSide(name("chat-a")), 4);
    assert_eq!(text, "Reopen & Continue=Run:4:0|Cancel=Run:4:1");
    assert_eq!((REOPEN_INDEX, CANCEL_INDEX), (0, 1));
    let open = card("reopen", "open", "hello");
    assert_eq!(decide_reopen(4, REOPEN_INDEX, Some(&open), Some(&on())), ReopenDecision::Reopen { card_id: 4 });
    assert_eq!(decide_reopen(4, CANCEL_INDEX, Some(&open), Some(&on())), ReopenDecision::Cancel { card_id: 4 });
}

#[test]
fn every_other_tap_is_handled() {
    let open = card("reopen", "open", "hello");
    let wrong = [
        (4, 2, Some(&open), Some(on())),
        (5, 0, Some(&open), Some(on())),
        (4, 0, None, Some(on())),
        (4, 0, Some(&open), Some(at("chat-a", 6, 7, 90))),
        (4, 0, Some(&open), Some(at("chat-a", 5, 8, 90))),
        (4, 0, Some(&open), None),
        (4, 0, Some(&open), Some(at("chat-a", 5, 7, 91))),
    ];
    for (id, index, c, on) in wrong {
        assert_eq!(decide_reopen(id, index, c, on.as_ref()), ReopenDecision::Handled, "{id} {index} {on:?}");
    }
    for state in ["used", "cancelled"] {
        assert_eq!(decide_reopen(4, 0, Some(&card("reopen", state, "hello")), Some(&on())), ReopenDecision::Handled);
    }
    let unsent = CardRow { message: None, ..open.clone() };
    assert_eq!(decide_reopen(4, 0, Some(&unsent), Some(&on())), ReopenDecision::Handled);
    let run = CardRow { kind: "run".into(), ..open };
    assert_eq!(decide_reopen(4, 0, Some(&run), Some(&on())), ReopenDecision::Handled);
}

#[test]
fn each_outcome_has_one_true_line() {
    let ok = |s| reopen_reply(&Ok(Some(s)));
    assert_eq!(ok(Sent::Queued { pending: 1 }), (ANSWER_REOPENED, None));
    assert_eq!(ok(Sent::QueuedWithError { pending: 1 }), (ANSWER_NOT_STARTED, Some(ANSWER_NOT_STARTED)));
    assert_eq!(ok(Sent::Lost), (ANSWER_NOT_QUEUED, Some(ANSWER_NOT_QUEUED)));
    assert_eq!(ok(Sent::Refused(Route::Queue)), (ANSWER_FULL, Some(ANSWER_FULL)));
    assert_eq!(reopen_reply(&Ok(None)), (ANSWER_HANDLED, None));
    assert_eq!(reopen_reply(&Err(AppError::NotFound)), (ANSWER_HANDLED, None));
    assert_eq!(reopen_reply(&Err(AppError::Storage)), (ANSWER_CANCELLED, Some(REOPEN_FAILED)));
}

#[test]
fn the_fixed_lines_are_plain_and_short() {
    let all = [
        DONE_LINE,
        ARCHIVED_LINE,
        REOPEN_LABEL,
        CANCEL_LABEL,
        ANSWER_REOPENED,
        ANSWER_CANCELLED,
        REOPEN_FAILED,
        ANSWER_FULL,
        ANSWER_NOT_QUEUED,
        ANSWER_NOT_STARTED,
    ];
    for line in all {
        assert!(!line.contains('\u{2014}') && line.split('.').all(|s| s.split_whitespace().count() <= 20), "{line}");
    }
}
