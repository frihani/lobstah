use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

use lobstah_tasks::{Opened, Outcome};

use super::fakes::{Scripted, task};
use crate::cards::Multi;
use crate::fanout::Cards;

fn script(opens: Option<Opened>, outcomes: Vec<(i64, Outcome)>) -> Arc<dyn Cards> {
    Arc::new(Scripted { opens, outcomes, asked: AtomicUsize::new(0) })
}

fn two(a: Vec<(i64, Outcome)>, b: Vec<(i64, Outcome)>) -> Arc<dyn Cards> {
    let list = vec![script(Some(Opened { id: 1, wait_ms: 10 }), a), script(Some(Opened { id: 2, wait_ms: 20 }), b)];
    Multi::join(list).unwrap()
}

#[test]
fn no_channel_has_no_cards_and_one_channel_is_itself() {
    assert!(Multi::join(Vec::new()).is_none());
    let one = Multi::join(vec![script(Some(Opened { id: 7, wait_ms: 3 }), Vec::new())]).unwrap();
    assert_eq!(one.permission_requested(&task(), "s", "t", "d"), Some(Opened { id: 7, wait_ms: 3 }));
}

#[test]
fn the_first_answer_from_any_channel_wins() {
    let both = two(vec![(1, Outcome::Pending)], vec![(2, Outcome::Allow)]);
    assert_eq!(both.permission_requested(&task(), "s", "t", "d"), Some(Opened { id: 1, wait_ms: 20 }));
    assert_eq!(both.interaction_outcome(1), Outcome::Allow);
    let first = two(vec![(1, Outcome::Deny)], vec![(2, Outcome::Pending)]);
    first.permission_requested(&task(), "s", "t", "d");
    assert_eq!(first.interaction_outcome(1), Outcome::Deny);
}

#[test]
fn a_card_that_waits_is_pending_and_one_that_ended_everywhere_is_no_decision() {
    let waiting = two(vec![(1, Outcome::NoDecision)], vec![(2, Outcome::Pending)]);
    waiting.permission_requested(&task(), "s", "t", "d");
    assert_eq!(waiting.interaction_outcome(1), Outcome::Pending);
    let over = two(Vec::new(), Vec::new());
    over.permission_requested(&task(), "s", "t", "d");
    assert_eq!(over.interaction_outcome(1), Outcome::NoDecision);
    assert_eq!(over.interaction_outcome(1), Outcome::NoDecision);
    let none = Multi::join(vec![script(None, Vec::new()), script(None, Vec::new())]).unwrap();
    assert_eq!(none.permission_requested(&task(), "s", "t", "d"), None);
}

#[test]
fn question_and_plan_cards_open_on_each_channel_and_the_first_answer_wins() {
    let ask: &[(String, String)] = &[];
    let both = two(vec![(1, Outcome::Pending)], vec![(2, Outcome::Choice(1))]);
    assert_eq!(both.question_requested(&task(), "s", "q", ask), Some(Opened { id: 1, wait_ms: 20 }));
    assert_eq!(both.interaction_outcome(1), Outcome::Choice(1));
    let plan = two(vec![(1, Outcome::Pending)], vec![(2, Outcome::Deny)]);
    assert_eq!(plan.plan_requested(&task(), "s", "p", "x"), Some(Opened { id: 1, wait_ms: 20 }));
    assert_eq!(plan.interaction_outcome(1), Outcome::Deny);
    let one = Multi::join(vec![script(Some(Opened { id: 7, wait_ms: 3 }), Vec::new())]).unwrap();
    assert_eq!(one.question_requested(&task(), "s", "q", ask), Some(Opened { id: 7, wait_ms: 3 }));
    assert_eq!(one.plan_requested(&task(), "s", "p", "x"), Some(Opened { id: 7, wait_ms: 3 }));
}
