use lobstah_core::channel::permission::{card_text, note_text};
use lobstah_tasks::{InteractionRow, Opened, Outcome};

use super::fakes::{FakeSide, NOW, Seen, Store, flow, lock, row, task};
use crate::cards::{ALLOW_INDEX, DENY_INDEX, EXPIRY_DEFAULT_MS, decide, expiry_ms, keyboard};
use crate::fanout::Cards;

#[test]
fn the_keyboard_has_two_buttons_and_the_override_needs_a_loopback_base() {
    let text = keyboard(&FakeSide(super::fakes::name("chat-a")), 12);
    assert_eq!(text, "Allow once=Perm:12:1|Deny=Perm:12:0");
    let on = super::fakes::message("chat-a", 77);
    assert_eq!(decide(12, ALLOW_INDEX, Some(&row(12)), Some(&on), 10), Some(true));
    assert_eq!(decide(12, DENY_INDEX, Some(&row(12)), Some(&on), 10), Some(false));
    assert_eq!(expiry_ms(Some("500"), true), 500);
    assert_eq!(expiry_ms(Some("500"), false), EXPIRY_DEFAULT_MS);
    assert_eq!(expiry_ms(Some("0"), true), EXPIRY_DEFAULT_MS);
    assert_eq!(expiry_ms(None, true), EXPIRY_DEFAULT_MS);
}

#[test]
fn a_card_opens_with_its_text_and_two_buttons_and_wakes_the_sender() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    let got = flow("chat-a", &store, &seen).permission_requested(&task(), "s", "Bash", "ls -la");
    assert_eq!(got, Some(Opened { id: 1, wait_ms: 615_000 }));
    let opened = lock(&store.opened).clone();
    let text = card_text("Bash", "ls -la").as_str().to_owned();
    assert_eq!(opened, [("chat-a".to_owned(), text, "Allow once=Perm:1:1|Deny=Perm:1:0".to_owned())]);
    let stored = lock(&store.rows)[0].1.clone();
    assert_eq!((stored.expires_at, stored.state.as_str()), (NOW + 600_000, "pending"));
    assert_eq!(seen.wakes.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn a_request_in_the_terminal_queues_one_note_with_no_buttons() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    flow("chat-a", &store, &seen).permission_at_terminal(&task(), "s", "Bash", "ls");
    assert_eq!(lock(&store.notes).clone(), [format!("chat-a {}", note_text("Bash", "ls").as_str())]);
    assert!(lock(&store.opened).is_empty());
    store.fault(|f| f.note = true);
    flow("chat-a", &store, &seen).permission_at_terminal(&task(), "s", "Bash", "ls");
    assert_eq!(seen.lines(), [format!("chat-a: a permission note could not be queued for task {}", task())]);
}

#[test]
fn the_outcome_follows_the_row() {
    let ended = |kind: &str, state: &str, answer: Option<&str>, expires_at: i64| InteractionRow {
        kind: kind.to_owned(),
        state: state.to_owned(),
        answer: answer.map(str::to_owned),
        expires_at,
        ..row(1)
    };
    let cases = [
        (ended("permission", "pending", None, 1000), Outcome::Pending),
        (ended("permission", "pending", None, 5), Outcome::NoDecision),
        (ended("permission", "resolved", Some("allow"), 1000), Outcome::Allow),
        (ended("permission", "resolved", Some("deny"), 1000), Outcome::Deny),
        (ended("permission", "resolved", Some("always"), 1000), Outcome::NoDecision),
        (ended("permission", "cancelled", None, 1000), Outcome::NoDecision),
        (ended("plan", "resolved", Some("allow"), 1000), Outcome::Allow),
        (ended("plan", "pending", None, 1000), Outcome::Pending),
        (ended("question", "pending", None, 1000), Outcome::Pending),
        (ended("question", "resolved", None, 1000), Outcome::Choice(2)),
        (ended("question", "cancelled", None, 1000), Outcome::NoDecision),
        (ended("other", "pending", None, 1000), Outcome::NoDecision),
    ];
    for (r, want) in cases {
        let (store, seen) = (Store::with(vec![("chat-a", r.clone())]), Seen::default());
        if r.kind == "question" && r.state == "resolved" {
            lock(&store.choices).push((1, 2));
        }
        assert_eq!(flow("chat-a", &store, &seen).interaction_outcome(1), want, "{r:?}");
    }
}

#[test]
fn presence_pending_card_hand_over_and_the_other_cards_follow_the_present_rules() {
    let (store, seen) = (Store::with(vec![("chat-a", row(1))]), Seen::default());
    let cards = flow("chat-a", &store, &seen);
    assert_eq!(cards.presence_window_s(), 30);
    assert_eq!(cards.pending_card(1), Some((task(), "s".to_owned(), 5)));
    assert_eq!(cards.pending_card(2), None);
    assert!(cards.hand_over(1, 3));
    assert_eq!(cards.question_requested(&task(), "s", "q", &[]), Some(Opened { id: 2, wait_ms: 615_000 }));
    assert_eq!(cards.plan_requested(&task(), "s", "p", "x"), Some(Opened { id: 3, wait_ms: 615_000 }));
    let off = crate::cards::Permission::new(
        std::sync::Arc::new(FakeSide(super::fakes::name("chat-a"))),
        std::sync::Arc::clone(&store) as std::sync::Arc<dyn crate::cards::CardStore>,
        crate::cards::Config { enabled: false, ..super::fakes::cfg() },
        seen.env(),
    );
    assert_eq!(off.presence_window_s(), 0);
    assert_eq!(off.permission_requested(&task(), "s", "Bash", "ls"), None);
    off.permission_at_terminal(&task(), "s", "Bash", "ls");
    assert!(
        lock(&store.notes).is_empty() && lock(&store.opened).len() == 2,
        "only the question and plan cards of above"
    );
}
