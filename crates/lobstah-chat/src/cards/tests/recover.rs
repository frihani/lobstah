//! The recover list and card: the ported tests of the old tool file, on the neutral flow.
//!
//! Old name to new name, with the Telegram input each case stood for:
//! - `the_buttons_are_in_order_with_their_data`: same name. `c:4:N` is `Recover:4:N` here.
//! - `every_other_tap_is_handled`: same name. `c:4:3` is index 3, `c:5:0` is card 5, `r:4:0` and `p:4:0` are
//!   `Run:4:0` and `Perm:4:0`, `junk` is an id the side did not make, no data is the same, chat 6 is area 6,
//!   thread 8 and no thread are thread 8 and no place, message 91 is message 91.
//! - `only_an_open_interrupted_task_gets_a_card`, `the_list_names_each_task_and_caps_with_a_count`,
//!   `the_card_text_and_lines_are_plain_and_short`, `each_recover_outcome_has_one_true_line`: same names.
//! - `a_tap_of_the_wrong_kind_on_a_card_row_is_refused` (recover halves): same name.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::surface::MessageRef;
use lobstah_core::state::Recovery as R;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, CardRow, Recovered};

use super::fake_menu::{Cards, FakeDesk, at, card, menu, session, tap};
use super::fakes::FakeWire;
use crate::cards::recover::{Choice, RecoverDecision, decide_recover};
use crate::cards::*;

const FOOT: &str = "the footer of the channel";

fn on() -> MessageRef {
    at("chat-a", 5, 7, 90)
}

fn open() -> CardRow {
    card("run", "open", RECOVER_PAYLOAD)
}

/// The events and the desk calls of one tap on a store that holds the recover card.
fn tapped(data: &str, on: Option<MessageRef>) -> (Vec<String>, Vec<String>, Arc<Cards>) {
    let (store, desk, wire) = (Cards::new(&["t"]), FakeDesk::new(&[]), FakeWire::new());
    store.add(open());
    menu("chat-a", &store, &Arc::new(AtomicUsize::new(0))).tap(&wire, &desk, &tap(data, on));
    (wire.events(), desk.calls(), store)
}

#[test]
fn the_buttons_are_in_order_with_their_data() {
    let text = recover_keyboard(&super::fakes::FakeSide(super::fakes::name("chat-a")), 4);
    assert_eq!(text, "Recover & Continue=Recover:4:0|Leave Paused=Recover:4:1|Mark Done=Recover:4:2");
    let want = [Choice::Recover, Choice::Leave, Choice::Done];
    for (index, choice) in (0_u32..).zip(want) {
        assert_eq!(decide_recover(4, index, Some(&open()), Some(&on())), RecoverDecision::Take { card_id: 4, choice });
    }
}

#[test]
fn every_other_tap_is_handled() {
    let o = open();
    let wrong = [
        (4, 3, Some(&o), Some(on())),
        (5, 0, Some(&o), Some(on())),
        (4, 0, None, Some(on())),
        (4, 0, Some(&o), Some(at("chat-a", 6, 7, 90))),
        (4, 0, Some(&o), Some(at("chat-a", 5, 8, 90))),
        (4, 0, Some(&o), None),
        (4, 0, Some(&o), Some(at("chat-a", 5, 7, 91))),
    ];
    for (id, index, c, on) in wrong {
        assert_eq!(decide_recover(id, index, c, on.as_ref()), RecoverDecision::Handled, "{id} {index} {on:?}");
    }
    for state in ["used", "cancelled"] {
        let used = card("run", state, RECOVER_PAYLOAD);
        assert_eq!(decide_recover(4, 0, Some(&used), Some(&on())), RecoverDecision::Handled);
    }
    let unsent = CardRow { message: None, ..o.clone() };
    assert_eq!(decide_recover(4, 0, Some(&unsent), Some(&on())), RecoverDecision::Handled);
    let other = CardRow { payload: "[\"ls\"]".into(), ..o };
    assert_eq!(decide_recover(4, 0, Some(&other), Some(&on())), RecoverDecision::Handled);
    for data in ["Run:4:0", "Perm:4:0", "Question:4:0", "junk"] {
        let (events, calls, store) = tapped(data, Some(on()));
        assert_eq!(events, ["answer Already handled"], "{data}");
        assert!(calls.is_empty(), "{data}");
        assert_eq!(store.get(4).map(|c| c.state), Some("open".to_owned()), "{data}");
    }
}

#[test]
fn only_an_open_interrupted_task_gets_a_card() {
    for l in [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived] {
        for r in [R::None, R::Resumable, R::InterruptedWork, R::Recovering] {
            let want = if l == Lifecycle::Open && r == R::InterruptedWork { Offer::Card } else { Offer::Plain };
            assert_eq!(offer(l, r), want, "{l:?} {r:?}");
        }
    }
    let store = Cards::new(&["t"]);
    let m = menu("chat-a", &store, &Arc::new(AtomicUsize::new(0)));
    let plain = FakeDesk { state: Some((Lifecycle::Done, R::None)), ..FakeDesk::new(&[]) };
    assert_eq!(m.offer_recover(&plain, &super::fake_menu::place("chat-a"), "t"), RecoverOffered::NotNeeded);
    let gone = FakeDesk { state: None, ..FakeDesk::new(&[]) };
    assert_eq!(m.offer_recover(&gone, &super::fake_menu::place("chat-a"), "t"), RecoverOffered::Failed);
    assert!(store.queued().is_empty() && store.get(1).is_none());
    let desk = FakeDesk::new(&[]);
    assert_eq!(m.offer_recover(&desk, &super::fake_menu::place("chat-a"), "t"), RecoverOffered::Queued);
    assert_eq!(
        store.queued(),
        ["chat-a This task was interrupted while Claude was working. \
          Recover & Continue=Recover:1:0|Leave Paused=Recover:1:1|Mark Done=Recover:1:2"]
    );
    assert_eq!(store.get(1).map(|c| (c.kind, c.payload)), Some(("run".to_owned(), "recover-card".to_owned())));
}

#[test]
fn the_list_names_each_task_and_caps_with_a_count() {
    let line = |n: u32| Outgoing::new(&format!("a{n}  title {n}"));
    let two = list_text(&[line(1), line(2)], 2, FOOT);
    assert_eq!(two.as_str(), format!("2 task(s) need recovery:\na1  title 1\na2  title 2\n{FOOT}"));
    let lines: Vec<Outgoing> = (0..20).map(line).collect();
    let many = list_text(&lines, 23, FOOT);
    let shown: Vec<&str> = many.as_str().lines().collect();
    assert_eq!(shown.len(), 23);
    assert_eq!(shown[0], "23 task(s) need recovery:");
    assert_eq!(shown[21], "and 3 more");
    assert_eq!(shown[22], FOOT);
    let tasks: Vec<(String, String)> = (0..25).map(|n| (format!("id{n}"), format!("t{n}"))).collect();
    assert_eq!(list_lines(&tasks).len(), LIST_MAX);
    let desk = FakeDesk { listed: Some(tasks), ..FakeDesk::new(&[]) };
    let RecoverList::Text(text) = recover_list(&desk, FOOT) else { panic!("a list") };
    assert!(text.as_str().starts_with("25 task(s) need recovery:\nid0  t0\n") && text.as_str().contains("and 5 more"));
    assert_eq!(recover_list(&FakeDesk::new(&[]), FOOT), RecoverList::Empty);
    assert_eq!(recover_list(&FakeDesk { listed: None, ..FakeDesk::new(&[]) }, FOOT), RecoverList::Failed);
}

#[test]
fn the_card_text_and_lines_are_plain_and_short() {
    assert_eq!(CARD_TEXT, "This task was interrupted while Claude was working.");
    let all = [
        NONE_LINE,
        NOT_NEEDED,
        CARD_TEXT,
        RECOVER_LABEL,
        LEAVE_LABEL,
        DONE_LABEL,
        ANSWER_RECOVERING,
        ANSWER_LEFT,
        ANSWER_DONE,
        ANSWER_STALE,
        ANSWER_FAILED,
        LINE_RECOVERING,
        LINE_LEFT,
        LINE_STALE,
        LINE_RUNNING,
        LINE_FAILED,
    ];
    for line in all {
        assert!(!line.contains('\u{2014}') && !line.contains('\u{b7}'), "{line}");
        assert!(line.split(['.', ':']).all(|s| s.split_whitespace().count() <= 20), "{line}");
    }
}

#[test]
fn each_recover_outcome_has_one_true_line() {
    let session = |resumed| Ok(Recovered::Session(session(resumed)));
    assert_eq!(recover_reply(&session(true)), (ANSWER_RECOVERING, LINE_RECOVERING));
    assert_eq!(recover_reply(&session(false)), (ANSWER_STALE, LINE_RUNNING));
    assert_eq!(recover_reply(&Err(AppError::TaskDone)), (ANSWER_STALE, LINE_STALE));
    assert_eq!(recover_reply(&Err(AppError::Runtime)), (ANSWER_FAILED, LINE_FAILED));
    assert_eq!(recover_reply(&Err(AppError::RecoveryRequired)), (ANSWER_FAILED, LINE_FAILED));
}

#[test]
fn a_tap_of_the_wrong_kind_on_a_card_row_is_refused() {
    let run = card("run", "open", r#"["a","b","c"]"#);
    let reopen = card("reopen", "open", "");
    assert_eq!(decide_recover(4, 0, Some(&run), Some(&on())), RecoverDecision::Handled);
    assert_eq!(decide_recover(4, 0, Some(&reopen), Some(&on())), RecoverDecision::Handled);
    let (events, calls, store) = tapped("Run:4:0", Some(on()));
    assert_eq!((events, calls), (vec!["answer Already handled".to_owned()], Vec::<String>::new()));
    assert_eq!(store.get(4).map(|c| c.state), Some("open".to_owned()), "a run tap never takes a recover card");
}

#[test]
fn each_button_takes_the_card_clears_it_and_says_its_line() {
    let cases = [
        ("Recover:4:0", "answer Recovering.", "say_card 4 Recovering. Claude resumes the same session.", "recover t"),
        (
            "Recover:4:1",
            "answer Left paused.",
            "say_card 4 Left paused. Nothing changed. Run /recover to review it again.",
            "",
        ),
        ("Recover:4:2", "answer Done.", "say_card 4 Task marked done.", "mark_done t"),
    ];
    for (data, answer, said, last) in cases {
        let (events, calls, store) = tapped(data, Some(on()));
        assert_eq!(events, ["clear", answer, said], "{data}");
        assert_eq!(calls.last().map(String::as_str).filter(|_| !last.is_empty()), (!last.is_empty()).then_some(last));
        assert_eq!(store.get(4).map(|c| c.state), Some("used".to_owned()), "{data}");
    }
}
