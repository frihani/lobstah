//! The safety rules of the run menu and reopen cards, each with its test.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use lobstah_core::channel::surface::MessageRef;
use lobstah_tasks::{AppError, Sent};

use super::fake_menu::{Cards, FakeDesk, at, card, menu, place, tap};
use super::fakes::{FakeWire, Seen, Store, flow, row};
use crate::cards::*;

fn wakes() -> Arc<AtomicUsize> {
    Arc::new(AtomicUsize::new(0))
}

fn shown() -> MessageRef {
    at("chat-a", 5, 7, 90)
}

/// A store with task `t` and one offered run card (id 1) shown at message 90.
fn offered(commands: &[&str]) -> (Arc<Cards>, FakeDesk) {
    let (store, desk) = (Cards::new(&["t"]), FakeDesk::new(commands));
    assert_eq!(menu("chat-a", &store, &wakes()).offer(&desk, &place("chat-a"), "t"), Offered::Queued);
    store.show(1, 90);
    (store, desk)
}

#[test]
fn the_run_menu_offers_only_the_recent_commands_of_the_task() {
    let (store, desk) = (Cards::new(&["t"]), FakeDesk::new(&["a", "b", "c", "d"]));
    let w = wakes();
    assert_eq!(menu("chat-a", &store, &w).offer(&desk, &place("chat-a"), "t"), Offered::Queued);
    assert_eq!(desk.calls(), ["recent t 3"]);
    assert_eq!(store.get(1).map(|c| c.payload), Some(r#"["a","b","c"]"#.to_owned()));
    assert_eq!(store.queued(), ["chat-a Tap a command to run it. a=Run:1:0|b=Run:1:1|c=Run:1:2"]);
    assert_eq!(w.load(Ordering::SeqCst), 1);
    let none = FakeDesk::new(&[]);
    assert_eq!(menu("chat-a", &store, &w).offer(&none, &place("chat-a"), "t"), Offered::NoRecent);
    let down = FakeDesk { recent_fails: true, ..FakeDesk::new(&["a"]) };
    assert_eq!(menu("chat-a", &store, &w).offer(&down, &place("chat-a"), "t"), Offered::Failed);
    store.fault(|f| f.create = true);
    assert_eq!(menu("chat-a", &store, &w).offer(&desk, &place("chat-a"), "t"), Offered::Failed);
    let unknown = Cards::new(&[]);
    assert_eq!(menu("chat-a", &unknown, &w).offer(&desk, &place("chat-a"), "t"), Offered::Failed);
    assert!(unknown.queued().is_empty());
}

#[test]
fn a_newer_menu_cancels_the_older_card_and_clears_its_buttons() {
    let (store, desk) = offered(&["a"]);
    assert_eq!(menu("chat-a", &store, &wakes()).offer(&desk, &place("chat-a"), "t"), Offered::Queued);
    assert_eq!(store.get(1).map(|c| c.state), Some("cancelled".to_owned()));
    assert!(desk.calls().contains(&"clear_card 1".to_owned()));
    store.show(2, 91);
    let wire = FakeWire::new();
    menu("chat-a", &store, &wakes()).tap(&wire, &desk, &tap("Run:1:0", Some(shown())));
    assert_eq!(wire.events(), ["answer Already handled"]);
}

#[test]
fn a_tap_runs_exactly_the_stored_command_and_a_repeat_tap_is_ignored() {
    let (store, desk) = offered(&["a", "b", "c"]);
    let (m, wire) = (menu("chat-a", &store, &wakes()), FakeWire::new());
    m.tap(&wire, &desk, &tap("Run:1:1", Some(shown())));
    m.tap(&wire, &desk, &tap("Run:1:1", Some(shown())));
    m.tap(&wire, &desk, &tap("Run:1:0", Some(shown())));
    assert_eq!(wire.events(), ["clear", "answer Running.", "answer Already handled", "answer Already handled"]);
    assert_eq!(desk.calls().iter().filter(|c| c.starts_with("run ")).collect::<Vec<_>>(), ["run t b"]);
    assert_eq!(store.get(1).map(|c| c.state), Some("used".to_owned()));
}

#[test]
fn free_text_and_an_index_past_the_offer_run_nothing() {
    let (store, desk) = offered(&["a", "b"]);
    let (m, wire) = (menu("chat-a", &store, &wakes()), FakeWire::new());
    for data in ["Run:1:2", "Run:1:4294967295", "Run:99:0", "rm -rf /", "Recover:1:0", "Run:1:0 extra"] {
        m.tap(&wire, &desk, &tap(data, Some(shown())));
    }
    assert_eq!(wire.events(), ["answer Already handled"; 6]);
    assert!(desk.calls().iter().all(|c| !c.starts_with("run ")));
    assert_eq!(store.get(1).map(|c| c.state), Some("open".to_owned()));
}

#[test]
fn a_refused_run_answers_not_run_and_says_the_fixed_line() {
    let (store, base) = offered(&["a"]);
    let desk = FakeDesk { run_err: Some(|| AppError::TaskDone), ..base };
    let wire = FakeWire::new();
    menu("chat-a", &store, &wakes()).tap(&wire, &desk, &tap("Run:1:0", Some(shown())));
    assert_eq!(wire.events(), ["clear", "answer Not run.", "say_card 1 This task is not open. Nothing was run."]);
}

#[test]
fn a_reopen_happens_only_by_a_tap_on_the_reopen_button_of_that_task() {
    let (store, desk) = (Cards::new(&["t"]), FakeDesk::new(&[]));
    let m = menu("chat-a", &store, &wakes());
    assert_eq!(m.ask_reopen(&desk, &place("chat-a"), "t", "hello"), Ok(()));
    assert_eq!(store.queued(), ["chat-a This task is archived. Reopen & Continue=Run:1:0|Cancel=Run:1:1"]);
    store.show(1, 90);
    let wire = FakeWire::new();
    for (data, on) in [
        ("Run:1:2", Some(shown())),
        ("Run:1:0", Some(at("chat-a", 5, 7, 91))),
        ("Run:1:0", Some(at("chat-a", 5, 8, 90))),
        ("Run:1:0", None),
        ("Perm:1:0", Some(shown())),
    ] {
        m.tap(&wire, &desk, &tap(data, on));
    }
    assert!(desk.calls().is_empty());
    m.tap(&wire, &desk, &tap("Run:1:1", Some(shown())));
    assert!(desk.calls().is_empty(), "a cancel reopens nothing");
    assert_eq!(wire.events().last().map(String::as_str), Some("answer Not reopened. Nothing was sent."));
    let wire = FakeWire::new();
    assert_eq!(m.ask_reopen(&desk, &place("chat-a"), "t", "hello"), Ok(()));
    store.show(2, 90);
    m.tap(&wire, &desk, &tap("Run:2:0", Some(shown())));
    m.tap(&wire, &desk, &tap("Run:2:0", Some(shown())));
    assert_eq!(desk.calls().iter().filter(|c| c.starts_with("reopen")).collect::<Vec<_>>(), ["reopen t hello"]);
    assert_eq!(wire.events(), ["clear", "answer Reopened.", "answer Already handled"]);
}

#[test]
fn a_reopen_card_for_a_task_that_is_not_found_is_not_made() {
    let (store, desk) = (Cards::new(&["t"]), FakeDesk { lifecycle: None, ..FakeDesk::new(&[]) });
    let m = menu("chat-a", &store, &wakes());
    assert!(m.ask_reopen(&desk, &place("chat-a"), "t", "hello").is_err());
    assert!(store.queued().is_empty() && store.get(1).is_none());
    store.fault(|f| f.enqueue = true);
    let desk = FakeDesk { lifecycle: Some(lobstah_core::task::Lifecycle::Done), ..FakeDesk::new(&[]) };
    assert_eq!(m.ask_reopen(&desk, &place("chat-a"), "t", "hello"), Ok(()));
    assert_eq!(desk.logs(), ["chat-a: a card could not be queued"]);
}

#[test]
fn every_failure_does_nothing_and_answers_the_fixed_line() {
    let line = |f: fn(&mut super::fake_menu::MenuFaults), want: &str, log: &[&str]| {
        let (store, desk) = offered(&["a"]);
        store.fault(f);
        let wire = FakeWire::new();
        menu("chat-a", &store, &wakes()).tap(&wire, &desk, &tap("Run:1:0", Some(shown())));
        assert_eq!(wire.events(), [format!("answer {want}")]);
        assert_eq!(desk.logs(), log);
        assert!(desk.calls().iter().all(|c| !c.starts_with("run ")));
    };
    line(|f| f.find = true, "Not run.", &["chat-a: the card lookup failed"]);
    line(|f| f.take = true, "Not run.", &["chat-a: the card take failed"]);
    for state in ["used", "cancelled"] {
        let (store, desk) = offered(&["a"]);
        lock_state(&store, state);
        let wire = FakeWire::new();
        menu("chat-a", &store, &wakes()).tap(&wire, &desk, &tap("Run:1:0", Some(shown())));
        assert_eq!(wire.events(), ["answer Already handled"]);
    }
    let (store, desk) = (Cards::new(&["t"]), FakeDesk::new(&[]));
    store.add(card("reopen", "open", "hello"));
    store.fault(|f| f.take = true);
    let wire = FakeWire::new();
    menu("chat-a", &store, &wakes()).tap(&wire, &desk, &tap("Run:4:0", Some(shown())));
    assert_eq!(wire.events(), ["answer Not reopened. Nothing was sent."]);
    assert!(desk.calls().is_empty());
    let wire = FakeWire::new();
    store.fault(|f| f.take = false);
    let desk = FakeDesk { reopen_with: || Err(AppError::Storage), ..FakeDesk::new(&[]) };
    menu("chat-a", &store, &wakes()).tap(&wire, &desk, &tap("Run:4:0", Some(shown())));
    assert_eq!(
        wire.events(),
        [
            "clear",
            "answer Not reopened. Nothing was sent.",
            "say_card 4 Lobstah could not reopen this task. Nothing was sent."
        ]
    );
    let wire = FakeWire::new();
    let refused = FakeDesk { reopen_with: || Ok(Some(Sent::Lost)), ..FakeDesk::new(&[]) };
    store.add(card("reopen", "open", "x"));
    menu("chat-a", &store, &wakes()).tap(&wire, &refused, &tap("Run:4:0", Some(shown())));
    assert_eq!(wire.events(), ["answer Already handled"]);
}

fn lock_state(store: &Cards, state: &str) {
    if let Some(c) = super::fakes::lock(&store.rows).iter_mut().find(|c| c.id == 1) {
        c.state = state.to_owned();
    }
}

#[test]
fn a_tap_never_acts_on_a_card_of_another_channel() {
    let (store, desk) = (Cards::new(&["t"]), FakeDesk::new(&[]));
    let other = lobstah_tasks::CardRow { surface: at("chat-b", 5, 7, 0).surface, ..card("run", "open", r#"["a"]"#) };
    store.add(lobstah_tasks::CardRow { id: 1, ..other });
    store.show(1, 90);
    let wire = FakeWire::new();
    menu("chat-a", &store, &wakes()).tap(&wire, &desk, &tap("Run:1:0", Some(shown())));
    assert_eq!(wire.events(), ["answer Already handled"]);
    assert!(desk.calls().is_empty());
    assert_eq!(store.get(1).map(|c| c.state), Some("open".to_owned()));
    let at_b = at("chat-b", 5, 7, 90);
    assert_eq!(
        crate::cards::MenuStore::take(&*store, 1, &at_b).map(|c| c.map(|c| c.state)),
        Ok(Some("used".to_owned()))
    );
    let wrong = lobstah_tasks::CardRow { id: 2, ..card("run", "open", r#"["a"]"#) };
    store.add(wrong);
    store.show(2, 90);
    assert_eq!(crate::cards::MenuStore::take(&*store, 2, &at_b).map(|c| c.is_none()), Ok(true));
}

#[test]
fn the_dispatcher_sends_each_action_to_its_own_flow() {
    let (cards, desk, seen) = (Cards::new(&["t"]), FakeDesk::new(&[]), Seen::default());
    cards.add(card("run", "open", r#"["a"]"#));
    let store = Store::with(vec![("chat-a", row(1))]);
    let (perm, m) = (flow("chat-a", &store, &seen), menu("chat-a", &cards, &wakes()));
    let wire = FakeWire::new();
    route(&perm, &m, &wire, &desk, &tap("Run:4:0", Some(shown())));
    route(&perm, &m, &wire, &desk, &tap("Recover:4:0", Some(shown())));
    route(&perm, &m, &wire, &desk, &tap("junk", Some(shown())));
    assert_eq!(wire.events(), ["clear", "answer Running.", "answer Already handled", "answer Already handled"]);
    let wire = FakeWire::new();
    route(&perm, &m, &wire, &desk, &tap("Perm:1:1", Some(at("chat-a", 9, 3, 77))));
    assert_eq!(wire.events()[1], "answer Allowed once.");
    assert_eq!(desk.calls(), ["run t a"], "a card action runs one command and stops nothing");
}

#[test]
fn card_text_is_redacted_and_a_log_line_holds_ids_only() {
    let key = format!("{}{}", "Bearer abcdef0123", "456789abcdef");
    let command = format!("curl -H {key}");
    let (store, desk) = offered(&[&command]);
    let text = store.queued().join(" ");
    assert!(!text.contains("abcdef") && text.contains("redacted"), "{text}");
    assert_eq!(store.get(1).map(|c| c.payload.contains("abcdef")), Some(true), "the stored command stays exact");
    store.fault(|f| f.take = true);
    menu("chat-a", &store, &wakes()).tap(&FakeWire::new(), &desk, &tap("Run:1:0", Some(shown())));
    assert_eq!(desk.logs(), ["chat-a: the card take failed"]);
    let (store, desk) = (Cards::new(&["t"]), FakeDesk::new(&[]));
    let m = menu("chat-a", &store, &wakes());
    assert_eq!(m.ask_reopen(&desk, &place("chat-a"), "t", &format!("secret {key}")), Ok(()));
    assert!(!store.queued().join(" ").contains("abcdef"));
    store.fault(|f| f.enqueue = true);
    assert_eq!(m.ask_reopen(&desk, &place("chat-a"), "t", &format!("secret {key}")), Ok(()));
    assert!(desk.logs().iter().all(|l| !l.contains("abcdef")), "{:?}", desk.logs());
}
