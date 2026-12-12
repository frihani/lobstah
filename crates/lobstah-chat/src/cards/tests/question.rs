//! The question card: the card, the note, the tap, and one test per product safety rule.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use lobstah_core::channel::ids::{ActionId, AreaId, MessageId, ThreadId};
use lobstah_core::channel::question::{answered_line, card_text, note_text};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{InteractionRow, Opened, Outcome};

use super::fakes::{FakeSide, FakeWire, Faults, NOW, Seen, Store, flow, kind_row, lock, message, name, surface, task};
use super::tapping::act;
use crate::cards::{Config, Permission, Side, Tap, decide, decide_question, options_json, question_keyboard};
use crate::fanout::Cards;

const ANSWERED: &str = "answer Already answered.";

fn qact(card: u64, index: u32) -> ActionId {
    ActionId::parse(&format!("Question:{card}:{index}")).unwrap()
}

fn q(id: i64) -> InteractionRow {
    kind_row(id, "question")
}

fn options() -> Vec<(String, String)> {
    vec![("Yes".to_owned(), "d".to_owned()), ("No".to_owned(), String::new()), ("Maybe".to_owned(), String::new())]
}

/// A store with the row and three stored options for it.
fn qstore(r: InteractionRow) -> Arc<Store> {
    let id = r.id;
    let store = Store::with(vec![("chat-a", r)]);
    store.count(id, 3);
    store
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
fn only_a_question_callback_on_the_stored_card_decides() {
    let q = q(4);
    let on = message("chat-a", 77);
    assert_eq!(decide_question(4, 2, Some(&q), 3, Some(&on), 10), Some(2));
    assert_eq!(decide_question(4, 3, Some(&q), 3, Some(&on), 10), None);
    assert_eq!(decide_question(4, 7, Some(&q), 3, Some(&on), 10), None);
    assert_eq!(decide_question(4, 0, Some(&q), 3, Some(&on), 1000), None);
    assert_eq!(decide_question(4, 0, None, 3, Some(&on), 10), None);
    assert_eq!(decide_question(4, 0, Some(&kind_row(4, "permission")), 3, Some(&on), 10), None);
    assert_eq!(decide_question(5, 0, Some(&q), 3, Some(&on), 10), None);
    for other in [Some(at(8, 3, 77)), Some(at(9, 4, 77)), None, Some(at(9, 3, 78))] {
        assert_eq!(decide_question(4, 0, Some(&q), 3, other.as_ref(), 10), None);
    }
    let none = InteractionRow { message: None, ..q.clone() };
    assert_eq!(decide_question(4, 0, Some(&none), 3, Some(&on), 10), None);
    for state in ["resolved", "cancelled", "expired"] {
        let done = InteractionRow { state: state.to_owned(), ..q.clone() };
        assert_eq!(decide_question(4, 0, Some(&done), 3, Some(&on), 10), None);
    }
    let (store, seen, wire) = (qstore(self::q(4)), Seen::default(), FakeWire::new());
    tap_at(&flow("chat-a", &store, &seen), &wire, act(4, 0), 77);
    no_decision(&store, &wire, 4);
}

#[test]
fn a_permission_decision_never_takes_a_question_row() {
    let q = q(4);
    assert_eq!(decide(4, 1, Some(&q), Some(&message("chat-a", 77)), 10), None);
}

#[test]
fn the_keyboard_has_one_button_per_option_with_no_text_in_the_data() {
    let key = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    let options = vec![
        ("Yes".to_owned(), "d".to_owned()),
        (key, String::new()),
        (String::new(), String::new()),
        ("é".repeat(100), String::new()),
    ];
    let text = question_keyboard(&FakeSide(name("chat-a")), 12, &options);
    let buttons: Vec<(&str, &str)> = text.split('|').filter_map(|b| b.rsplit_once('=')).collect();
    let data: Vec<&str> = buttons.iter().map(|b| b.1).collect();
    assert_eq!(data, ["Question:12:0", "Question:12:1", "Question:12:2", "Question:12:3"]);
    assert_eq!(buttons[0].0, "Yes");
    assert!(buttons[1].0.contains("redacted") && !buttons[1].0.contains("abcdefghij"));
    assert_eq!(buttons[2].0, "(empty)");
    assert_eq!(buttons[3].0.chars().count(), 40);
}

#[test]
fn the_options_are_stored_as_json_with_each_character_escaped() {
    assert_eq!(options_json(&[]), "[]");
    let odd = vec![("a\"b\\c".to_owned(), "x\ny\u{1}é".to_owned())];
    assert_eq!(options_json(&odd), "[{\"description\":\"x\\ny\\u0001é\",\"label\":\"a\\\"b\\\\c\"}]");
}

#[test]
fn a_question_card_opens_with_its_text_and_one_button_per_option_and_wakes_the_sender() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    let got = flow("chat-a", &store, &seen).question_requested(&task(), "s", "Ready?", &options());
    assert_eq!(got, Some(Opened { id: 1, wait_ms: 615_000 }));
    let text = card_text("Ready?", &options()).as_str().to_owned();
    let kb = "Yes=Question:1:0|No=Question:1:1|Maybe=Question:1:2".to_owned();
    assert_eq!(lock(&store.opened).clone(), [("chat-a".to_owned(), text, kb)]);
    let stored = lock(&store.rows)[0].1.clone();
    assert_eq!(
        (stored.kind.as_str(), stored.state.as_str(), stored.expires_at),
        ("question", "pending", NOW + 600_000)
    );
    assert_eq!(lock(&store.options).clone(), [(1, 3)]);
    assert_eq!(seen.wakes.load(Ordering::SeqCst), 1);
}

#[test]
fn a_question_in_the_terminal_queues_one_note_with_no_buttons() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    flow("chat-a", &store, &seen).question_at_terminal(&task(), "s", "Ready?");
    assert_eq!(lock(&store.notes).clone(), [format!("chat-a {}", note_text("Ready?").as_str())]);
    assert!(lock(&store.opened).is_empty());
    store.fault(|f| f.note = true);
    flow("chat-a", &store, &seen).question_at_terminal(&task(), "s", "Ready?");
    assert_eq!(seen.lines(), [format!("chat-a: a question note could not be queued for task {}", task())]);
}

#[test]
fn a_tap_resolves_clears_answers_says_and_moves_the_turn_on() {
    let (store, seen, wire) = (qstore(q(1)), Seen::default(), FakeWire::new());
    let cards = flow("chat-a", &store, &seen);
    tap_at(&cards, &wire, qact(1, 1), 77);
    let t = task();
    assert_eq!(
        wire.events(),
        [
            "clear".to_owned(),
            "answer Answered.".to_owned(),
            format!("say 1 {}", answered_line(1)),
            format!("question_turn {t}")
        ]
    );
    assert!(store.calls().contains(&"resolve_choice 1 1 chat-a".to_owned()));
    assert_eq!(cards.interaction_outcome(1), Outcome::Choice(1));
    let (store, seen, wire) = (qstore(q(1)), Seen::default(), FakeWire::failing());
    tap_at(&flow("chat-a", &store, &seen), &wire, qact(1, 0), 77);
    assert_eq!(seen.lines(), ["chat-a: the turn did not leave QUESTION"]);
}

#[test]
fn a_card_offers_only_one_button_per_stored_option() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    flow("chat-a", &store, &seen).question_requested(&task(), "s", "Ready?", &options());
    let kb = lock(&store.opened)[0].2.clone();
    assert_eq!(kb.split('|').count(), options().len());
    assert_eq!(lock(&store.options).clone(), [(1, 3)], "the stored count is the button count");
    for other in [3, 4, 7, u32::MAX] {
        let (store, seen, wire) = (qstore(q(1)), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, qact(1, other), 77);
        no_decision(&store, &wire, 1);
    }
    let side = FakeSide(name("chat-a"));
    assert_eq!(side.read(&ActionId::parse("Always:1:1").unwrap()), None, "no other action exists");
}

#[test]
fn any_failure_is_no_decision() {
    let on_row = |r: InteractionRow, f: fn(&mut Faults)| {
        let (store, seen, wire) = (qstore(r), Seen::default(), FakeWire::new());
        store.fault(f);
        let cards = flow("chat-a", &store, &seen);
        let outcome = cards.interaction_outcome(1);
        tap_at(&cards, &wire, qact(1, 0), 77);
        (outcome, wire.events(), store.state(1), store.calls())
    };
    let answered = vec![ANSWERED.to_owned()];
    let pending = Some(("pending".to_owned(), None));
    let (o, e, s, _) = on_row(q(1), |f| f.read = true);
    assert_eq!((o, e, s), (Outcome::NoDecision, answered.clone(), pending.clone()), "a read fault");
    let (o, e, _, _) = on_row(q(1), |f| f.expire = true);
    assert_eq!((o, e.first().cloned()), (Outcome::NoDecision, Some("clear".to_owned())), "expire does not block a tap");
    let (_, e, s, _) = on_row(q(1), |f| f.resolve = true);
    assert_eq!((e, s), (answered.clone(), pending.clone()), "a store fault on resolve");
    let (_, e, s, calls) = on_row(q(1), |f| f.count = true);
    assert_eq!((e, s), (answered.clone(), pending), "a store fault on the option count");
    assert!(!calls.iter().any(|c| c.starts_with("resolve")));
    let (o, e, _, _) = on_row(InteractionRow { expires_at: 5, ..q(1) }, |_| {});
    assert_eq!((o, e), (Outcome::NoDecision, answered.clone()), "expired");
    assert_eq!(on_row(InteractionRow { cleared: true, ..q(1) }, |_| {}).1, answered, "cleared");
    assert_eq!(on_row(kind_row(1, "permission"), |_| {}).1, answered, "a permission row");
    for bad in ["Run:1:0", "Question:x:0", "Question:1", "zzz"] {
        let (store, seen, wire) = (qstore(q(1)), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, ActionId::parse(bad).unwrap(), 77);
        no_decision(&store, &wire, 1);
    }
    let (store, seen, wire) = (qstore(q(1)), Seen::default(), FakeWire::new());
    tap_at(&flow("chat-a", &store, &seen), &wire, qact(1, 0), 78);
    no_decision(&store, &wire, 1);
    let nowhere = FakeWire::new();
    flow("chat-a", &store, &seen).tap(&nowhere, &Tap { action: qact(1, 0), on: None });
    no_decision(&store, &nowhere, 1);
    let unknown = FakeWire::new();
    flow("chat-a", &store, &seen).tap(&unknown, &Tap { action: qact(9, 0), on: None });
    assert_eq!(unknown.events(), [ANSWERED]);
    let none = Arc::new(Store { surface_of: None, ..Store::default() });
    assert_eq!(flow("chat-a", &none, &seen).question_requested(&task(), "s", "q", &options()), None, "no place");
    store.fault(|f| f.open = true);
    assert_eq!(flow("chat-a", &store, &seen).question_requested(&task(), "s", "q", &options()), None);
    store.fault(|f| f.no_surface = true);
    assert_eq!(flow("chat-a", &store, &seen).question_requested(&task(), "s", "q", &options()), None);
    let off = Permission::new(
        Arc::new(FakeSide(name("chat-a"))),
        Arc::clone(&store) as Arc<dyn crate::cards::CardStore>,
        Config { enabled: false, ..super::fakes::cfg() },
        seen.env(),
    );
    assert_eq!(off.question_requested(&task(), "s", "q", &options()), None, "the switch is off");
    off.question_at_terminal(&task(), "s", "q");
    assert!(lock(&store.notes).is_empty());
}

#[test]
fn a_resolved_question_with_no_stored_choice_is_no_decision() {
    let (store, seen) = (qstore(InteractionRow { state: "resolved".to_owned(), ..q(1) }), Seen::default());
    assert_eq!(lock(&store.choices).len(), 0);
    assert_eq!(flow("chat-a", &store, &seen).interaction_outcome(1), Outcome::NoDecision);
}

#[test]
fn the_first_response_wins_and_a_tap_on_a_cleared_or_ended_card_does_nothing() {
    let (store, seen) = (qstore(q(1)), Seen::default());
    let cards = flow("chat-a", &store, &seen);
    let (first, second) = (FakeWire::new(), FakeWire::new());
    tap_at(&cards, &first, qact(1, 0), 77);
    tap_at(&cards, &second, qact(1, 1), 77);
    assert_eq!(store.state(1), Some(("resolved".to_owned(), None)));
    assert_eq!(second.events(), [ANSWERED], "the loser changes nothing");
    assert_eq!(cards.interaction_outcome(1), Outcome::Choice(0));
    for (state, cleared) in [("cancelled", false), ("expired", false), ("handover", false), ("pending", true)] {
        let r = InteractionRow { state: state.to_owned(), cleared, ..q(2) };
        let (store, seen, wire) = (qstore(r), Seen::default(), FakeWire::new());
        tap_at(&flow("chat-a", &store, &seen), &wire, qact(2, 0), 77);
        assert_eq!(wire.events(), [ANSWERED], "{state} {cleared}");
        assert!(!store.calls().iter().any(|c| c.starts_with("resolve")), "{state} {cleared}");
    }
}

#[test]
fn a_tap_from_channel_a_never_answers_an_interaction_of_channel_b() {
    let (store, seen, wire) = (Store::with(vec![("chat-b", q(1))]), Seen::default(), FakeWire::new());
    store.count(1, 3);
    tap_at(&flow("chat-a", &store, &seen), &wire, qact(1, 0), 77);
    no_decision(&store, &wire, 1);
    assert!(store.calls().iter().filter(|c| c.starts_with("row ")).all(|c| c == "row chat-a 1"));
    assert!(store.calls().contains(&"row chat-a 1".to_owned()), "the row is loaded by the own channel");
    assert_eq!(flow("chat-a", &store, &seen).interaction_outcome(1), Outcome::NoDecision);
    let b_wire = FakeWire::new();
    flow("chat-b", &store, &seen).tap(&b_wire, &Tap { action: qact(1, 1), on: Some(message("chat-b", 77)) });
    assert!(store.calls().contains(&"resolve_choice 1 1 chat-b".to_owned()));
}

#[test]
fn all_card_text_is_redacted_and_log_lines_hold_ids_only() {
    let key = ["sk", "-ant-", "api03-", "abcdefghijklmnopqrstuvwxyz0123456789"].concat();
    let ask = format!("Use {key} for https://example.test?");
    let options = vec![(key.clone(), format!("d {key}")), ("No".to_owned(), String::new())];
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    let cards = flow("chat-a", &store, &seen);
    cards.question_requested(&task(), "s", &ask, &options);
    cards.question_at_terminal(&task(), "s", &ask);
    let shown = format!("{:?} {:?}", lock(&store.opened), lock(&store.notes));
    assert!(!shown.contains("abcdefghij") && shown.contains("redacted"), "{shown}");
    store.fault(|f| {
        f.open = true;
        f.note = true;
    });
    cards.question_requested(&task(), "s", &ask, &options);
    cards.question_at_terminal(&task(), "s", &ask);
    let (store, wire) = (qstore(q(1)), FakeWire::new());
    store.fault(|f| f.resolve = true);
    tap_at(&flow("chat-a", &store, &seen), &wire, qact(1, 0), 77);
    let lines = seen.lines().join("\n");
    assert_eq!(seen.lines().len(), 3, "{lines}");
    assert!(!lines.contains("abcdefghij") && !lines.contains("example.test") && !lines.contains("Maybe"), "{lines}");
    assert!(lines.contains(task().as_str()));
}
