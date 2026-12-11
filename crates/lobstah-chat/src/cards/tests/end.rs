use std::sync::Arc;

use super::fakes::{FakeChannel, FakeSide, Seen, Store, lock, name, row};
use crate::cards::{CLOSED_LINE, CardEnd, EXPIRED_LINE, HANDOVER_LINE, end_line};

#[test]
fn each_ended_state_has_one_fixed_line_and_a_tap_state_has_none() {
    assert_eq!(end_line("expired"), Some(EXPIRED_LINE));
    assert_eq!(end_line("cancelled"), Some(CLOSED_LINE));
    assert_eq!(end_line("handover"), Some(HANDOVER_LINE));
    for state in ["resolved", "pending", ""] {
        assert_eq!(end_line(state), None, "{state}");
    }
}

#[test]
fn the_lines_are_plain_and_short() {
    for line in [EXPIRED_LINE, CLOSED_LINE, HANDOVER_LINE] {
        assert!(!line.contains('\u{2014}') && line.split('.').all(|s| s.split_whitespace().count() <= 20));
    }
}

fn card_end(store: &Arc<Store>, channel: &Arc<FakeChannel>, seen: &Seen) -> CardEnd {
    let side = Arc::new(FakeSide(name("chat-a")));
    CardEnd::new(
        Arc::clone(store) as Arc<dyn crate::cards::CardStore>,
        side,
        Arc::clone(channel) as Arc<dyn lobstah_delivery::Channel>,
        seen.env(),
    )
}

fn ended(state: &str) -> lobstah_tasks::InteractionRow {
    lobstah_tasks::InteractionRow { state: state.to_owned(), ..row(1) }
}

#[test]
fn an_ended_card_loses_its_buttons_once_and_gets_one_line() {
    let (store, channel, seen) = (Store::with(Vec::new()), FakeChannel::new("chat-a", false), Seen::default());
    let end = card_end(&store, &channel, &seen);
    lock(&store.ended).push(ended("expired"));
    end.tick(5000);
    assert_eq!(lock(&channel.cleared).clone(), [("77".to_owned(), true)], "a quick clear");
    assert_eq!(lock(&store.queued).clone(), [format!("chat-a 3 {EXPIRED_LINE}")]);
    lock(&store.ended).push(ended("cancelled"));
    end.tick(5500);
    assert_eq!(lock(&store.queued).len(), 1, "one pass a second");
    end.tick(6000);
    assert_eq!(lock(&store.queued).clone(), [format!("chat-a 3 {EXPIRED_LINE}"), format!("chat-a 3 {CLOSED_LINE}")]);
    assert_eq!(seen.wakes.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(seen.lines().is_empty(), "no log");
}

#[test]
fn a_failed_clear_still_queues_the_line_and_a_failed_take_or_enqueue_does_nothing() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    let rejecting = FakeChannel::new("chat-a", true);
    lock(&store.ended).push(ended("handover"));
    card_end(&store, &rejecting, &seen).tick(1);
    assert_eq!(lock(&store.queued).clone(), [format!("chat-a 3 {HANDOVER_LINE}")]);
    store.fault(|f| f.take = true);
    lock(&store.ended).push(ended("expired"));
    card_end(&store, &rejecting, &seen).tick(1);
    assert_eq!(lock(&store.queued).len(), 1);
    store.fault(|f| {
        f.take = false;
        f.enqueue = true;
    });
    let wakes = seen.wakes.load(std::sync::atomic::Ordering::SeqCst);
    card_end(&store, &rejecting, &seen).tick(1);
    assert_eq!((lock(&store.queued).len(), seen.wakes.load(std::sync::atomic::Ordering::SeqCst)), (1, wakes));
}

#[test]
fn a_row_with_unusable_ids_and_a_message_of_another_channel_get_nothing() {
    let (store, seen) = (Store::with(Vec::new()), Seen::default());
    let channel = FakeChannel::new("chat-a", false);
    lock(&store.ended).push(lobstah_tasks::InteractionRow { message: None, ..ended("expired") });
    card_end(&store, &channel, &seen).tick(1);
    assert!(lock(&channel.cleared).is_empty() && lock(&store.queued).is_empty());
    let other = FakeChannel::new("chat-b", false);
    lock(&store.ended).push(ended("expired"));
    card_end(&store, &other, &seen).tick(1);
    assert!(lock(&other.cleared).is_empty(), "the channel rejects a message of channel a");
}
