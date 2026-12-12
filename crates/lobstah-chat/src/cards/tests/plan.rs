//! The plan approval card: the card, the note, the tap, and one test per product safety rule.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use lobstah_core::channel::ids::{ActionId, AreaId, MessageId, ThreadId};
use lobstah_core::channel::plan::{APPROVE_INDEX, CHANGE_INDEX, card_text, note_text};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{InteractionRow, Opened, Outcome};

use super::fakes::{FakeSide, FakeWire, Faults, NOW, Seen, Store, flow, kind_row, lock, message, name, surface, task};
use super::tapping::act;
use crate::cards::{Config, Permission, Tap, decide, decide_plan, plan_keyboard};
use crate::fanout::Cards;

const ANSWERED: &str = "answer Already answered.";

fn p(id: i64) -> InteractionRow {
    kind_row(id, "plan")
}

fn tap_at(flow: &Permission, wire: &FakeWire, action: ActionId, msg: i64) {
    flow.tap(wire, &Tap { action, on: Some(message("chat-a", msg)) });
}

fn at(area: i64, thread: i64, msg: i64) -> MessageRef {
    MessageRef {
        surface: SurfaceRef {
            area: AreaId::from_number(area),
            thread: ThreadId::from_number(thread),
            ..surface("chat-a")
        },
        id: MessageId::from_number(msg),
    }
}

fn no_decision(store: &Store, wire: &FakeWire, id: i64) {
    assert_eq!(wire.events(), [ANSWERED], "only the fixed answer");
    assert!(!store.calls().iter().any(|c| c.starts_with("resolve")), "no write");
    assert_eq!(store.state(id), Some(("pending".to_owned(), None)), "the card stays pending");
}

#[test]
fn only_a_perm_callback_on_the_stored_plan_card_decides() {
    let r = p(4);
    let on = message("chat-a", 77);
    assert_eq!(decide_plan(4, APPROVE_INDEX, Some(&r), Some(&on), 10), Some(true));
    assert_eq!(decide_plan(4, CHANGE_INDEX, Some(&r), Some(&on), 10), Some(false));
    assert_eq!(decide_plan(4, 2, Some(&r), Some(&on), 10), None);
    assert_eq!(decide_plan(4, 0, Some(&r), Some(&on), 1000), None);
    assert_eq!(decide_plan(4, 0, None, Some(&on), 10), None);
    assert_eq!(decide_plan(5, 0, Some(&r), Some(&on), 10), None);
    for other in [Some(at(8, 3, 77)), Some(at(9, 4, 77)), None, Some(at(9, 3, 78))] {
        assert_eq!(decide_plan(4, 0, Some(&r), other.as_ref(), 10), None);
    }
    let none = InteractionRow { message: None, ..r.clone() };
    assert_eq!(decide_plan(4, 0, Some(&none), Some(&on), 10), None);
    for state in ["resolved", "cancelled", "expired"] {
        let done = InteractionRow { state: state.to_owned(), ..r.clone() };
        assert_eq!(decide_plan(4, 0, Some(&done), Some(&on), 10), None);
    }
    let (store, seen, wire) = (Store::with(vec![("chat-a", p(4))]), Seen::default(), FakeWire::new());
    tap_at(&flow("chat-a", &store, &seen), &wire, ActionId::parse("Question:4:0").unwrap(), 77);
    no_decision(&store, &wire, 4);
}

#[test]
fn a_plan_tap_never_takes_another_kind_and_the_reverse() {
    let on = message("chat-a", 77);
    for kind in ["permission", "question"] {
        assert_eq!(decide_plan(4, 0, Some(&kind_row(4, kind)), Some(&on), 10), None, "{kind}");
    }
    let plan = p(4);
    assert_eq!(decide(4, 1, Some(&plan), Some(&on), 10), None);
    assert_eq!(decide(4, 0, Some(&plan), Some(&on), 10), None);
    assert_eq!(crate::cards::decide_question(4, 0, Some(&plan), 3, Some(&on), 10), None);
}

#[test]
fn the_keyboard_has_the_two_buttons_in_order_with_no_text_in_the_data() {
    let text = plan_keyboard(&FakeSide(name("chat-a")), 12);
    assert_eq!(text, "Approve plan=Perm:12:0|Tell Claude what to change=Perm:12:1");
    let on = message("chat-a", 77);
    assert_eq!(decide_plan(4, 0, Some(&p(4)), Some(&on), 10), Some(true));
    assert_eq!(decide_plan(4, 1, Some(&p(4)), Some(&on), 10), Some(false));
}

#[test]
fn a_plan_card_opens_with_its_text_and_two_buttons_and_wakes_the_sender() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    let got = flow("chat-a", &store, &seen).plan_requested(&task(), "s", "/a/plan.md", "Do it");
    assert_eq!(got, Some(Opened { id: 1, wait_ms: 615_000 }));
    let text = card_text("/a/plan.md", "Do it").as_str().to_owned();
    let kb = "Approve plan=Perm:1:0|Tell Claude what to change=Perm:1:1".to_owned();
    assert_eq!(lock(&store.opened).clone(), [("chat-a".to_owned(), text, kb)]);
    let stored = lock(&store.rows)[0].1.clone();
    assert_eq!((stored.kind.as_str(), stored.state.as_str(), stored.expires_at), ("plan", "pending", NOW + 600_000));
    assert_eq!(seen.wakes.load(Ordering::SeqCst), 1);
}

#[test]
fn a_plan_in_the_terminal_queues_one_note_with_no_buttons() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    flow("chat-a", &store, &seen).plan_at_terminal(&task(), "s");
    assert_eq!(lock(&store.notes).clone(), [format!("chat-a {}", note_text().as_str())]);
    assert!(lock(&store.opened).is_empty());
    store.fault(|f| f.note = true);
    flow("chat-a", &store, &seen).plan_at_terminal(&task(), "s");
    assert_eq!(seen.lines(), [format!("chat-a: a plan note could not be queued for task {}", task())]);
}

#[test]
fn an_approve_tap_resolves_clears_answers_says_and_a_change_tap_asks_for_changes() {
    let (store, seen, wire) = (Store::with(vec![("chat-a", p(1))]), Seen::default(), FakeWire::new());
    let cards = flow("chat-a", &store, &seen);
    tap_at(&cards, &wire, act(1, APPROVE_INDEX), 77);
    let t = task();
    assert_eq!(
        wire.events(),
        [
            "clear".to_owned(),
            "answer Plan approved.".to_owned(),
            "say 1 Plan approved.".to_owned(),
            format!("turn {t}")
        ]
    );
    assert!(store.calls().contains(&"resolve_plan 1 allow chat-a".to_owned()));
    assert_eq!(cards.interaction_outcome(1), Outcome::Allow);
    let (store, seen, wire) = (Store::with(vec![("chat-a", p(1))]), Seen::default(), FakeWire::failing());
    tap_at(&flow("chat-a", &store, &seen), &wire, act(1, CHANGE_INDEX), 77);
    assert!(wire.events().contains(&"answer Send your changes as the next message.".to_owned()));
    assert_eq!(store.state(1), Some(("resolved".to_owned(), Some("deny".to_owned()))));
    assert_eq!(seen.lines(), ["chat-a: the turn did not leave PERMISSION"]);
}

#[test]
fn a_card_offers_only_its_two_present_choices() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    flow("chat-a", &store, &seen).plan_requested(&task(), "s", "p", "x");
    let kb = lock(&store.opened)[0].2.clone();
    assert_eq!(kb.split('|').count(), 2);
    for other in [2, 3, 7, u32::MAX] {
        let (store, seen, wire) = (Store::with(vec![("chat-a", p(1))]), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, act(1, other), 77);
        no_decision(&store, &wire, 1);
    }
    for bad in ["Always:1:0", "Run:1:0"] {
        let (store, seen, wire) = (Store::with(vec![("chat-a", p(1))]), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, ActionId::parse(bad).unwrap(), 77);
        no_decision(&store, &wire, 1);
    }
}

#[test]
fn any_failure_is_no_decision() {
    let on_row = |r: InteractionRow, f: fn(&mut Faults)| {
        let (store, seen, wire) = (Store::with(vec![("chat-a", r)]), Seen::default(), FakeWire::new());
        store.fault(f);
        let cards = flow("chat-a", &store, &seen);
        let outcome = cards.interaction_outcome(1);
        tap_at(&cards, &wire, act(1, APPROVE_INDEX), 77);
        (outcome, wire.events(), store.state(1))
    };
    let answered = vec![ANSWERED.to_owned()];
    let pending = Some(("pending".to_owned(), None));
    let (o, e, s) = on_row(p(1), |f| f.read = true);
    assert_eq!((o, e, s), (Outcome::NoDecision, answered.clone(), pending.clone()), "a read fault");
    let (o, e, _) = on_row(p(1), |f| f.expire = true);
    assert_eq!((o, e.first().cloned()), (Outcome::NoDecision, Some("clear".to_owned())), "expire does not block a tap");
    let (_, e, s) = on_row(p(1), |f| f.resolve = true);
    assert_eq!((e, s), (answered.clone(), pending), "a store fault on resolve");
    let (o, e, _) = on_row(InteractionRow { expires_at: 5, ..p(1) }, |_| {});
    assert_eq!((o, e), (Outcome::NoDecision, answered.clone()), "expired");
    assert_eq!(on_row(InteractionRow { cleared: true, ..p(1) }, |_| {}).1, answered, "cleared");
    for bad in ["Perm:x:0", "Perm:1", "zzz"] {
        let (store, seen, wire) = (Store::with(vec![("chat-a", p(1))]), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, ActionId::parse(bad).unwrap(), 77);
        no_decision(&store, &wire, 1);
    }
    let (store, seen, wire) = (Store::with(vec![("chat-a", p(1))]), Seen::default(), FakeWire::new());
    tap_at(&flow("chat-a", &store, &seen), &wire, act(1, APPROVE_INDEX), 78);
    no_decision(&store, &wire, 1);
    let nowhere = FakeWire::new();
    flow("chat-a", &store, &seen).tap(&nowhere, &Tap { action: act(1, APPROVE_INDEX), on: None });
    no_decision(&store, &nowhere, 1);
    let none = Arc::new(Store { surface_of: None, ..Store::default() });
    assert_eq!(flow("chat-a", &none, &seen).plan_requested(&task(), "s", "p", "x"), None, "no place");
    store.fault(|f| f.open = true);
    assert_eq!(flow("chat-a", &store, &seen).plan_requested(&task(), "s", "p", "x"), None);
    store.fault(|f| f.no_surface = true);
    assert_eq!(flow("chat-a", &store, &seen).plan_requested(&task(), "s", "p", "x"), None);
    let off = Permission::new(
        Arc::new(FakeSide(name("chat-a"))),
        Arc::clone(&store) as Arc<dyn crate::cards::CardStore>,
        Config { enabled: false, ..super::fakes::cfg() },
        seen.env(),
    );
    assert_eq!(off.plan_requested(&task(), "s", "p", "x"), None, "the switch is off");
    off.plan_at_terminal(&task(), "s");
    assert!(lock(&store.notes).is_empty());
}

#[test]
fn the_first_response_wins_and_a_tap_on_a_cleared_or_ended_card_does_nothing() {
    let (store, seen) = (Store::with(vec![("chat-a", p(1))]), Seen::default());
    let cards = flow("chat-a", &store, &seen);
    let (first, second) = (FakeWire::new(), FakeWire::new());
    tap_at(&cards, &first, act(1, CHANGE_INDEX), 77);
    tap_at(&cards, &second, act(1, APPROVE_INDEX), 77);
    assert_eq!(store.state(1), Some(("resolved".to_owned(), Some("deny".to_owned()))));
    assert_eq!(second.events(), [ANSWERED], "the loser changes nothing");
    assert_eq!(cards.interaction_outcome(1), Outcome::Deny);
    for (state, cleared) in [("cancelled", false), ("expired", false), ("handover", false), ("pending", true)] {
        let r = InteractionRow { state: state.to_owned(), cleared, ..p(2) };
        let (store, seen, wire) = (Store::with(vec![("chat-a", r)]), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, act(2, APPROVE_INDEX), 77);
        assert_eq!(wire.events(), [ANSWERED], "{state} {cleared}");
        assert!(!store.calls().iter().any(|c| c.starts_with("resolve")), "{state} {cleared}");
    }
}

#[test]
fn a_tap_from_channel_a_never_answers_an_interaction_of_channel_b() {
    let (store, seen, wire) = (Store::with(vec![("chat-b", p(1))]), Seen::default(), FakeWire::new());
    tap_at(&flow("chat-a", &store, &seen), &wire, act(1, APPROVE_INDEX), 77);
    no_decision(&store, &wire, 1);
    assert!(store.calls().iter().filter(|c| c.starts_with("row ")).all(|c| c == "row chat-a 1"));
    assert!(store.calls().contains(&"row chat-a 1".to_owned()), "the row is loaded by the own channel");
    assert_eq!(flow("chat-a", &store, &seen).interaction_outcome(1), Outcome::NoDecision);
    let b_wire = FakeWire::new();
    flow("chat-b", &store, &seen).tap(&b_wire, &Tap { action: act(1, APPROVE_INDEX), on: Some(message("chat-b", 77)) });
    assert!(store.calls().contains(&"resolve_plan 1 allow chat-b".to_owned()));
}

#[test]
fn all_card_text_is_redacted_and_log_lines_hold_ids_only() {
    let key = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    let plan = format!("Call https://example.test with {key}");
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    let cards = flow("chat-a", &store, &seen);
    cards.plan_requested(&task(), "s", "/a/plan.md", &plan);
    cards.plan_at_terminal(&task(), "s");
    let shown = format!("{:?} {:?}", lock(&store.opened), lock(&store.notes));
    assert!(!shown.contains("abcdefghij") && shown.contains("redacted"), "{shown}");
    store.fault(|f| {
        f.open = true;
        f.note = true;
    });
    cards.plan_requested(&task(), "s", "/a/plan.md", &plan);
    cards.plan_at_terminal(&task(), "s");
    let (store, wire) = (Store::with(vec![("chat-a", p(1))]), FakeWire::new());
    store.fault(|f| f.resolve = true);
    tap_at(&flow("chat-a", &store, &seen), &wire, act(1, APPROVE_INDEX), 77);
    let lines = seen.lines().join("\n");
    assert_eq!(seen.lines().len(), 3, "{lines}");
    assert!(!lines.contains("abcdefghij") && !lines.contains("example.test") && !lines.contains("plan.md"), "{lines}");
    assert!(lines.contains(task().as_str()));
}
