//! The safety rules of the recover card, each with its test.

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use lobstah_core::channel::surface::MessageRef;
use lobstah_core::state::Recovery as R;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, Recovered};

use super::fake_menu::{Cards, FakeDesk, at, card, menu, place, session, tap};
use super::fakes::FakeWire;
use crate::cards::*;

fn on() -> MessageRef {
    at("chat-a", 5, 7, 90)
}

/// A store with task `t` and one recover card (id 4) shown at message 90 in `chat-a`.
fn store() -> Arc<Cards> {
    let store = Cards::new(&["t"]);
    store.add(card("run", "open", RECOVER_PAYLOAD));
    store
}

fn m(chan: &'static str, store: &Arc<Cards>) -> Menu {
    menu(chan, store, &Arc::new(AtomicUsize::new(0)))
}

#[test]
fn an_action_runs_only_by_a_tap_on_the_card_of_the_task_at_its_own_place_and_message() {
    let wrong = [
        ("Recover:4:0", Some(at("chat-a", 6, 7, 90))),
        ("Recover:4:0", Some(at("chat-a", 5, 8, 90))),
        ("Recover:4:0", Some(at("chat-a", 5, 7, 91))),
        ("Recover:4:0", None),
        ("Recover:9:0", Some(on())),
        ("Recover:4:7", Some(on())),
        ("Recover:4:4294967295", Some(on())),
        ("recover the task", Some(on())),
        ("/recover", Some(on())),
        ("Run:4:0", Some(on())),
    ];
    for (data, at) in wrong {
        let (store, desk, wire) = (store(), FakeDesk::new(&[]), FakeWire::new());
        m("chat-a", &store).tap(&wire, &desk, &tap(data, at));
        assert_eq!(wire.events(), ["answer Already handled"], "{data}");
        assert!(desk.calls().is_empty(), "{data}: {:?}", desk.calls());
        assert_eq!(store.get(4).map(|c| c.state), Some("open".to_owned()), "{data}");
    }
    let (store, desk) = (Cards::new(&["t"]), FakeDesk::new(&[]));
    assert_eq!(m("chat-a", &store).offer_recover(&desk, &place("chat-a"), "t"), RecoverOffered::Queued);
    assert_eq!(desk.calls(), ["recovery t"], "an offer reads the state and runs nothing");
}

#[test]
fn recovery_resumes_through_the_use_case_with_the_task_id_only() {
    let (store, desk, wire) = (store(), FakeDesk::new(&[]), FakeWire::new());
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:0", Some(on())));
    assert_eq!(desk.calls(), ["recovery t", "recover t"]);
    assert_eq!(wire.events()[1], "answer Recovering.");
}

#[test]
fn no_card_action_kills_a_live_runtime_or_does_more_than_its_use_case() {
    let allowed = ["recovery t", "recover t", "mark_done t"];
    for data in ["Recover:4:0", "Recover:4:1", "Recover:4:2"] {
        let (store, desk, wire) = (store(), FakeDesk::new(&[]), FakeWire::new());
        m("chat-a", &store).tap(&wire, &desk, &tap(data, Some(on())));
        assert!(desk.calls().iter().all(|c| allowed.contains(&c.as_str())), "{data}: {:?}", desk.calls());
    }
    let live = FakeDesk { recover_with: || Ok(Recovered::Session(session(false))), ..FakeDesk::new(&[]) };
    let (store, wire) = (store(), FakeWire::new());
    m("chat-a", &store).tap(&wire, &live, &tap("Recover:4:0", Some(on())));
    assert_eq!(live.calls(), ["recovery t", "recover t"]);
    assert_eq!(
        wire.events()[1..],
        ["answer This task no longer needs recovery.".to_owned(), format!("say_card 4 {LINE_RUNNING}")]
    );
}

#[test]
fn a_repeat_tap_does_nothing() {
    let (store, desk, wire) = (store(), FakeDesk::new(&[]), FakeWire::new());
    let menu = m("chat-a", &store);
    menu.tap(&wire, &desk, &tap("Recover:4:0", Some(on())));
    let (events, calls) = (wire.events().len(), desk.calls().len());
    menu.tap(&wire, &desk, &tap("Recover:4:0", Some(on())));
    menu.tap(&wire, &desk, &tap("Recover:4:2", Some(on())));
    assert_eq!(wire.events()[events..], ["answer Already handled", "answer Already handled"]);
    assert_eq!(desk.calls().len(), calls);
}

#[test]
fn any_failure_does_nothing_and_answers_its_fixed_line() {
    let (store, desk, wire) = (store(), FakeDesk::new(&[]), FakeWire::new());
    store.fault(|f| f.find = true);
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:0", Some(on())));
    assert_eq!(
        (wire.events(), desk.logs()),
        (vec!["answer Not run.".to_owned()], vec!["chat-a: the card lookup failed".to_owned()])
    );
    let (store, desk, wire) = (self::store(), FakeDesk::new(&[]), FakeWire::new());
    store.fault(|f| f.take = true);
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:0", Some(on())));
    assert_eq!(wire.events(), ["answer Could not recover."]);
    assert_eq!(desk.logs(), ["chat-a: the card take failed"]);
    assert!(desk.calls().is_empty());
    // A task that no longer needs recovery, and a failed state read, run no use case.
    for state in [Some((Lifecycle::Done, R::None)), None] {
        let (store, wire) = (self::store(), FakeWire::new());
        let desk = FakeDesk { state, ..FakeDesk::new(&[]) };
        m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:2", Some(on())));
        assert_eq!(
            wire.events(),
            [
                "clear".to_owned(),
                "answer This task no longer needs recovery.".to_owned(),
                format!("say_card 4 {LINE_STALE}")
            ]
        );
        assert_eq!(desk.calls(), ["recovery t"]);
    }
    let (store, wire) = (self::store(), FakeWire::new());
    let desk = FakeDesk { recover_with: || Err(AppError::Runtime), ..FakeDesk::new(&[]) };
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:0", Some(on())));
    assert_eq!(wire.events()[1..], ["answer Could not recover.".to_owned(), format!("say_card 4 {LINE_FAILED}")]);
    let desk = FakeDesk { done_with: || MarkDone::NotNeeded, ..FakeDesk::new(&[]) };
    let (store, wire) = (self::store(), FakeWire::new());
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:2", Some(on())));
    assert_eq!(
        wire.events()[1..],
        ["answer This task no longer needs recovery.".to_owned(), format!("say_card 4 {LINE_STALE}")]
    );
}

#[test]
fn a_failed_mark_done_does_nothing_more_and_says_the_line_it_is_given() {
    let (store, wire) = (store(), FakeWire::new());
    let desk = FakeDesk { done_with: || MarkDone::Failed("Could not mark done."), ..FakeDesk::new(&[]) };
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:2", Some(on())));
    assert_eq!(
        wire.events()[1..],
        ["answer Could not recover.".to_owned(), "say_card 4 Could not mark done.".to_owned()]
    );
    assert_eq!(desk.calls(), ["recovery t", "mark_done t"]);
}

#[test]
fn a_recover_of_a_done_task_answers_the_stale_line() {
    let (store, wire) = (store(), FakeWire::new());
    let desk = FakeDesk { recover_with: || Err(AppError::TaskDone), ..FakeDesk::new(&[]) };
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:0", Some(on())));
    assert_eq!(
        wire.events()[1..],
        ["answer This task no longer needs recovery.".to_owned(), format!("say_card 4 {LINE_STALE}")]
    );
    assert_eq!(desk.calls(), ["recovery t", "recover t"]);
}

#[test]
fn an_unknown_task_is_not_found_and_runs_no_use_case() {
    let (store, wire) = (store(), FakeWire::new());
    let desk = FakeDesk { known: vec![], ..FakeDesk::new(&[]) };
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:4:0", Some(on())));
    assert_eq!(desk.calls(), ["recovery t"]);
    assert_eq!(
        wire.events(),
        [
            "clear".to_owned(),
            "answer This task no longer needs recovery.".to_owned(),
            format!("say_card 4 {LINE_STALE}")
        ]
    );
}

#[test]
fn a_tap_loads_the_card_by_its_own_channel() {
    let (store, desk, wire) = (store(), FakeDesk::new(&[]), FakeWire::new());
    m("chat-b", &store).tap(&wire, &desk, &tap("Recover:4:0", Some(at("chat-b", 5, 7, 90))));
    assert_eq!(wire.events(), ["answer Already handled"]);
    assert!(desk.calls().is_empty());
    assert_eq!(store.get(4).map(|c| c.state), Some("open".to_owned()));
}

#[test]
fn no_button_offers_a_delete_or_a_purge() {
    let text = recover_keyboard(&super::fakes::FakeSide(super::fakes::name("chat-a")), 4).to_lowercase();
    assert!(!text.contains("delete") && !text.contains("purge") && !text.contains("archive"), "{text}");
    assert_eq!(text.matches('|').count(), 2);
}

#[test]
fn card_text_is_redacted_and_a_log_line_holds_ids_only() {
    let key = format!("{}{}", "Bearer abcdef0123", "456789abcdef");
    let tasks = vec![("a1".to_owned(), format!("curl -H {key}"))];
    let desk = FakeDesk { listed: Some(tasks), ..FakeDesk::new(&[]) };
    let RecoverList::Text(text) = recover_list(&desk, "foot") else { panic!("a list") };
    assert!(!text.as_str().contains("abcdef") && text.as_str().contains("redacted"), "{}", text.as_str());
    let store = Cards::new(&["t"]);
    store.fault(|f| f.enqueue = true);
    let desk = FakeDesk::new(&[]);
    assert_eq!(m("chat-a", &store).offer_recover(&desk, &place("chat-a"), "t"), RecoverOffered::Queued);
    assert_eq!(desk.logs(), ["chat-a: a card could not be queued"]);
    store.fault(|f| f.enqueue = false);
    store.fault(|f| f.take = true);
    store.show(1, 90);
    let wire = FakeWire::new();
    m("chat-a", &store).tap(&wire, &desk, &tap("Recover:1:0", Some(on())));
    assert!(desk.logs().iter().all(|l| l.starts_with("chat-a: ") && !l.contains("abcdef")), "{:?}", desk.logs());
}
