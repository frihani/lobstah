//! The run menu card: the ported tests of the old tool file, on the neutral flow.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use lobstah_tasks::{AppError, CardRow};

use super::fake_menu::{Cards, FakeDesk, at, card, menu, tap};
use super::fakes::FakeWire;
use crate::cards::reopen::decide_reopen;
use crate::cards::run::{RunDecision, decide_run};
use crate::cards::*;

const COMMANDS: &str = r#"["a","b","c"]"#;

fn on() -> lobstah_core::channel::surface::MessageRef {
    at("chat-a", 5, 7, 90)
}

#[test]
fn a_tap_on_the_right_message_runs_the_indexed_command() {
    let d = decide_run(4, 2, Some(&card("run", "open", COMMANDS)), Some(&on()));
    assert_eq!(d, RunDecision::Run { card_id: 4, index: 2 });
}

#[test]
fn every_other_tap_is_handled() {
    let open = card("run", "open", COMMANDS);
    let wrong = [
        (4, 3, Some(&open), Some(on())),
        (5, 0, Some(&open), Some(on())),
        (4, 0, None, Some(on())),
        (4, 0, Some(&open), Some(at("chat-a", 6, 7, 90))),
        (4, 0, Some(&open), Some(at("chat-a", 5, 8, 90))),
        (4, 0, Some(&open), None),
        (4, 0, Some(&open), Some(at("chat-a", 5, 7, 91))),
    ];
    for (id, index, c, on) in wrong {
        assert_eq!(decide_run(id, index, c, on.as_ref()), RunDecision::Handled, "{id} {index} {on:?}");
    }
    for state in ["used", "cancelled"] {
        assert_eq!(decide_run(4, 0, Some(&card("run", state, COMMANDS)), Some(&on())), RunDecision::Handled);
    }
    let unsent = CardRow { message: None, ..open };
    assert_eq!(decide_run(4, 0, Some(&unsent), Some(&on())), RunDecision::Handled);
    // An id the side did not make, a null tap and an action of another flow reach no card.
    let (store, wakes, desk, wire) =
        (Cards::new(&["t"]), Arc::new(AtomicUsize::new(0)), FakeDesk::new(&[]), FakeWire::new());
    store.add(card("run", "open", COMMANDS));
    for data in ["junk", "Perm:4:0", "Question:4:0"] {
        menu("chat-a", &store, &wakes).tap(&wire, &desk, &tap(data, Some(on())));
    }
    assert_eq!(wire.events(), ["answer Already handled"; 3]);
    assert!(desk.calls().is_empty());
    assert_eq!(store.get(4).map(|c| c.state), Some("open".to_owned()));
}

#[test]
fn a_tap_of_the_wrong_kind_on_a_card_row_is_refused() {
    let run = card("run", "open", COMMANDS);
    let recover = card("run", "open", "recover");
    let reopen = card("reopen", "open", "");
    assert_eq!(decide_run(4, 0, Some(&run), Some(&on())), RunDecision::Run { card_id: 4, index: 0 });
    assert_eq!(decide_run(4, 0, Some(&recover), Some(&on())), RunDecision::Handled);
    assert_eq!(decide_run(4, 0, Some(&reopen), Some(&on())), RunDecision::Handled);
    assert_eq!(decide_reopen(4, 0, Some(&run), Some(&on())), crate::cards::reopen::ReopenDecision::Handled);
}

#[test]
fn each_refusal_has_its_fixed_line() {
    let bad = |m| AppError::InvalidInput(m);
    let cases = [
        (bad("Claude is working. Run the command when it waits"), RUN_WORKING),
        (bad("Claude waits for an answer in the terminal. Answer it first"), RUN_WAITING),
        (bad("the task has no live Claude session to type into"), RUN_NOT_LIVE),
        (bad("the command is no longer offered"), RUN_STALE),
        (AppError::TaskDone, RUN_NOT_OPEN),
        (AppError::Runtime, RUN_FAILED),
    ];
    for (e, want) in cases {
        assert_eq!(run_refusal(&e), want);
    }
}

#[test]
fn the_fixed_lines_are_plain_and_short() {
    let all = [
        NO_RECENT,
        TAP_LINE,
        ANSWER_RUNNING,
        ANSWER_HANDLED,
        ANSWER_NOT_RUN,
        RUN_WORKING,
        RUN_WAITING,
        RUN_NOT_LIVE,
        RUN_STALE,
        RUN_NOT_OPEN,
        RUN_FAILED,
    ];
    for line in all {
        assert!(!line.contains('\u{2014}') && line.split('.').all(|s| s.split_whitespace().count() <= 20), "{line}");
    }
}

#[test]
fn the_stored_commands_read_back_and_a_bad_payload_holds_none() {
    let odd =
        vec!["a\"b\\c\u{1}\n".to_owned(), "\u{e9}\t\u{7f}".to_owned(), String::new(), "\u{65e5}\u{1f600}".to_owned()];
    assert_eq!(commands_of(&commands_json(&odd)), odd);
    assert_eq!(commands_of(r#" [ "a" , "b" ] "#), ["a", "b"]);
    assert_eq!(commands_of("[]"), Vec::<String>::new());
    for bad in ["", "junk", "[", r#"["a""#, r#"["a",]"#, r#"[1]"#, r#"["a"] x"#, r#"["\q"]"#, r#"["\ud800"]"#] {
        assert!(commands_of(bad).is_empty(), "{bad}");
    }
}
