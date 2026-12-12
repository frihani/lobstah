//! One test per product safety rule of the permission card.

use std::sync::Arc;

use lobstah_core::channel::ids::ActionId;
use lobstah_tasks::{InteractionRow, Outcome};

use super::fakes::{FakeSide, FakeWire, Seen, Store, flow, lock, message, name, row, task};
use super::tapping::act;
use crate::cards::{ALLOW_INDEX, DENY_INDEX, Side, Tap};
use crate::fanout::Cards;

fn tap_at(flow: &crate::cards::Permission, wire: &FakeWire, action: ActionId, msg: i64) {
    flow.tap(wire, &Tap { action, on: Some(message("chat-a", msg)) })
}

fn no_decision(store: &Store, wire: &FakeWire, id: i64) {
    assert_eq!(wire.events(), ["answer Already answered."], "only the fixed answer");
    assert!(!store.calls().iter().any(|c| c.starts_with("resolve")), "no write");
    assert_eq!(store.state(id), Some(("pending".to_owned(), None)), "the card stays pending");
}

#[test]
fn a_card_offers_only_allow_once_and_deny() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    flow("chat-a", &store, &seen).permission_requested(&task(), "s", "Bash", "ls");
    let kb = lock(&store.opened)[0].2.clone();
    assert_eq!(kb.split('|').count(), 2);
    assert_eq!(kb, "Allow once=Perm:1:1|Deny=Perm:1:0");
    for other in [2, 3, 7, u32::MAX] {
        let (store, seen, wire) = (Store::with(vec![("chat-a", row(1))]), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, act(1, other), 77);
        no_decision(&store, &wire, 1);
    }
    let side = FakeSide(name("chat-a"));
    assert_eq!(side.read(&ActionId::parse("Always:1:1").unwrap()), None, "no always-allow action exists");
}

#[test]
fn any_failure_is_no_decision() {
    let on_row = |r: InteractionRow, f: fn(&mut super::fakes::Faults)| {
        let (store, seen, wire) = (Store::with(vec![("chat-a", r)]), Seen::default(), FakeWire::new());
        store.fault(f);
        let cards = flow("chat-a", &store, &seen);
        let outcome = cards.interaction_outcome(1);
        tap_at(&cards, &wire, act(1, ALLOW_INDEX), 77);
        (outcome, wire.events(), store.state(1))
    };
    let answered = vec!["answer Already answered.".to_owned()];
    let pending = Some(("pending".to_owned(), None));
    let (o, e, s) = on_row(row(1), |f| f.read = true);
    assert_eq!((o, e, s), (Outcome::NoDecision, answered.clone(), pending.clone()));
    let (o, e, _) = on_row(row(1), |f| f.expire = true);
    assert_eq!(
        (o, e.first().cloned()),
        (Outcome::NoDecision, Some("clear".to_owned())),
        "expire fault does not block a tap"
    );
    let (_, e, s) = on_row(row(1), |f| f.resolve = true);
    assert_eq!((e, s), (answered.clone(), pending), "a store fault on resolve");
    let expired = InteractionRow { expires_at: 5, ..row(1) };
    let (o, e, _) = on_row(expired, |_| {});
    assert_eq!((o, e), (Outcome::NoDecision, answered.clone()), "expired");
    let cleared = InteractionRow { cleared: true, ..row(1) };
    assert_eq!(on_row(cleared, |_| {}).1, answered, "cleared");
    for bad in ["Run:1:1", "Perm:x:1", "Perm:1", "zzz"] {
        let (store, seen, wire) = (Store::with(vec![("chat-a", row(1))]), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, ActionId::parse(bad).unwrap(), 77);
        no_decision(&store, &wire, 1);
    }
    let (store, seen, wire) = (Store::with(vec![("chat-a", row(1))]), Seen::default(), FakeWire::new());
    tap_at(&flow("chat-a", &store, &seen), &wire, act(1, ALLOW_INDEX), 78);
    no_decision(&store, &wire, 1);
    let (nowhere, unknown) = (FakeWire::new(), FakeWire::new());
    flow("chat-a", &store, &seen).tap(&nowhere, &Tap { action: act(1, ALLOW_INDEX), on: None });
    flow("chat-a", &store, &seen).tap(&unknown, &Tap { action: act(9, ALLOW_INDEX), on: None });
    assert_eq!(
        (nowhere.events(), unknown.events()),
        (vec!["answer Already answered.".to_owned()], vec!["answer Already answered.".to_owned()])
    );
    let no_place = Store { surface_of: None, ..Store::default() };
    let none = flow("chat-a", &Arc::new(no_place), &seen);
    assert_eq!(none.permission_requested(&task(), "s", "Bash", "ls"), None, "no place, no card");
    store.fault(|f| f.open = true);
    assert_eq!(flow("chat-a", &store, &seen).permission_requested(&task(), "s", "Bash", "ls"), None);
    store.fault(|f| f.no_surface = true);
    assert_eq!(flow("chat-a", &store, &seen).permission_requested(&task(), "s", "Bash", "ls"), None);
}

#[test]
fn the_first_response_wins_and_a_tap_on_a_cleared_or_ended_card_does_nothing() {
    let (store, seen) = (Store::with(vec![("chat-a", row(1))]), Seen::default());
    let cards = flow("chat-a", &store, &seen);
    let (first, second) = (FakeWire::new(), FakeWire::new());
    tap_at(&cards, &first, act(1, DENY_INDEX), 77);
    tap_at(&cards, &second, act(1, ALLOW_INDEX), 77);
    assert_eq!(store.state(1), Some(("resolved".to_owned(), Some("deny".to_owned()))));
    assert_eq!(second.events(), ["answer Already answered."], "the loser clears and says nothing");
    assert_eq!(cards.interaction_outcome(1), Outcome::Deny);
    for (state, cleared) in [("cancelled", false), ("expired", false), ("handover", false), ("pending", true)] {
        let r = InteractionRow { state: state.to_owned(), cleared, ..row(2) };
        let (store, seen, wire) = (Store::with(vec![("chat-a", r)]), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, act(2, ALLOW_INDEX), 77);
        assert_eq!(wire.events(), ["answer Already answered."], "{state} {cleared}");
        assert!(!store.calls().iter().any(|c| c.starts_with("resolve")), "{state} {cleared}");
    }
}

#[test]
fn a_tap_from_channel_a_never_answers_an_interaction_of_channel_b() {
    let (store, seen, wire) = (Store::with(vec![("chat-b", row(1))]), Seen::default(), FakeWire::new());
    tap_at(&flow("chat-a", &store, &seen), &wire, act(1, ALLOW_INDEX), 77);
    assert_eq!(wire.events(), ["answer Already answered."]);
    assert_eq!(store.state(1), Some(("pending".to_owned(), None)));
    assert!(!store.calls().iter().any(|c| c.starts_with("resolve")), "no write for a row of another channel");
    assert!(store.calls().contains(&"row chat-a 1".to_owned()), "the row is loaded by the own channel");
    assert!(store.calls().iter().filter(|c| c.starts_with("row ")).all(|c| c == "row chat-a 1"));
    assert_eq!(flow("chat-a", &store, &seen).interaction_outcome(1), Outcome::NoDecision);
    let b_wire = FakeWire::new();
    flow("chat-b", &store, &seen).tap(&b_wire, &Tap { action: act(1, ALLOW_INDEX), on: Some(message("chat-b", 77)) });
    assert_eq!(store.state(1), Some(("resolved".to_owned(), Some("allow".to_owned()))));
    assert!(store.calls().contains(&"resolve 1 allow chat-b".to_owned()));
}

#[test]
fn all_card_text_is_redacted_and_log_lines_hold_ids_only() {
    let key = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    let detail = format!("curl -H 'x-api-key: {key}' https://example.test");
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    let cards = flow("chat-a", &store, &seen);
    cards.permission_requested(&task(), "s", "Bash", &detail);
    cards.permission_at_terminal(&task(), "s", "Bash", &detail);
    let shown = format!("{:?} {:?}", lock(&store.opened), lock(&store.notes));
    assert!(!shown.contains("abcdefghij") && shown.contains("redacted"), "{shown}");
    store.fault(|f| {
        f.open = true;
        f.note = true;
        f.resolve = true;
    });
    cards.permission_requested(&task(), "s", "Bash", &detail);
    cards.permission_at_terminal(&task(), "s", "Bash", &detail);
    let (store, wire) = (Store::with(vec![("chat-a", row(1))]), FakeWire::new());
    store.fault(|f| f.resolve = true);
    let broken = flow("chat-a", &store, &seen);
    tap_at(&broken, &wire, act(1, ALLOW_INDEX), 77);
    let lines = seen.lines().join("\n");
    assert_eq!(seen.lines().len(), 3, "{lines}");
    assert!(!lines.contains("abcdefghij") && !lines.contains("curl") && !lines.contains("example.test"), "{lines}");
    assert!(lines.contains(task().as_str()));
}
