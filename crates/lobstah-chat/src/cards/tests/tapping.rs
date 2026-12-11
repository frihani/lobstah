use lobstah_core::channel::ids::{ActionId, AreaId, MessageId, ThreadId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::InteractionRow;

use super::fakes::{FakeWire, Seen, Store, flow, message, row, surface, task};
use crate::cards::{ALLOW_INDEX, DENY_INDEX, Tap, Tapped, decide};

pub(super) fn act(card: u64, index: u32) -> ActionId {
    ActionId::parse(&format!("Perm:{card}:{index}")).unwrap()
}

#[test]
fn a_tap_on_the_stored_message_decides_and_anything_else_does_not() {
    let on = message("chat-a", 77);
    let r = row(4);
    assert_eq!(decide(4, 1, Some(&r), Some(&on), 10), Some(true));
    assert_eq!(decide(4, 0, Some(&r), Some(&on), 10), Some(false));
    assert_eq!(decide(4, 2, Some(&r), Some(&on), 10), None);
    assert_eq!(decide(4, 1, None, Some(&on), 10), None);
    assert_eq!(decide(4, 1, Some(&r), Some(&on), 1000), None);
    assert_eq!(decide(5, 1, Some(&r), Some(&on), 10), None);
    let at = |area: i64, thread: i64, msg: i64| MessageRef {
        surface: SurfaceRef {
            area: AreaId::from_number(area),
            thread: ThreadId::from_number(thread),
            ..surface("chat-a")
        },
        id: MessageId::from_number(msg),
    };
    for other in [Some(at(8, 3, 77)), Some(at(9, 4, 77)), None, Some(at(9, 3, 78))] {
        assert_eq!(decide(4, 1, Some(&r), other.as_ref(), 10), None);
    }
    for state in ["resolved", "cancelled", "expired"] {
        let ended = InteractionRow { state: state.to_owned(), ..row(4) };
        assert_eq!(decide(4, 1, Some(&ended), Some(&on), 10), None);
    }
    let cleared = InteractionRow { cleared: true, ..row(4) };
    assert_eq!(decide(4, 1, Some(&cleared), Some(&on), 10), None);
    let bad = InteractionRow { message: MessageId::parse("x").ok(), ..row(4) };
    assert_eq!(decide(4, 1, Some(&bad), Some(&on), 10), None);
}

#[test]
fn an_allow_tap_resolves_clears_answers_says_and_moves_the_turn_on() {
    let (store, seen, wire) = (Store::with(vec![("chat-a", row(1))]), Seen::default(), FakeWire::new());
    let done =
        flow("chat-a", &store, &seen).tap(&wire, &Tap { action: act(1, ALLOW_INDEX), on: Some(message("chat-a", 77)) });
    assert_eq!(done, Tapped::Done);
    let t = task();
    assert_eq!(
        wire.events(),
        ["clear".to_owned(), "answer Allowed once.".to_owned(), "say 1 Allowed once.".to_owned(), format!("turn {t}")]
    );
    assert_eq!(store.state(1), Some(("resolved".to_owned(), Some("allow".to_owned()))));
    assert!(store.calls().contains(&"resolve 1 allow chat-a".to_owned()));
    assert!(seen.lines().is_empty());
}

#[test]
fn a_deny_tap_says_denied_and_a_failed_turn_update_logs_ids_only() {
    let (store, seen, wire) = (Store::with(vec![("chat-a", row(1))]), Seen::default(), FakeWire::failing());
    flow("chat-a", &store, &seen).tap(&wire, &Tap { action: act(1, DENY_INDEX), on: Some(message("chat-a", 77)) });
    assert!(wire.events().contains(&"answer Denied.".to_owned()));
    assert_eq!(store.state(1), Some(("resolved".to_owned(), Some("deny".to_owned()))));
    assert_eq!(seen.lines(), ["chat-a: the turn did not leave PERMISSION"]);
}

#[test]
fn a_tap_on_a_plan_card_is_handed_back_and_nothing_is_answered() {
    let plan = InteractionRow { kind: "plan".to_owned(), ..row(1) };
    let (store, seen, wire) = (Store::with(vec![("chat-a", plan.clone())]), Seen::default(), FakeWire::new());
    let got =
        flow("chat-a", &store, &seen).tap(&wire, &Tap { action: act(1, ALLOW_INDEX), on: Some(message("chat-a", 77)) });
    assert_eq!(got, Tapped::Other(Box::new(plan)));
    assert!(wire.events().is_empty() && !store.calls().iter().any(|c| c.starts_with("resolve")));
}
