//! The channel store port: shared test helpers, and the per-channel rules (outbox key, surfaces, cursor).

use super::tests_outbox::{open, scratch};
use super::*;
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::{AreaId, ChannelName, MessageId, ThreadId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{
    ChannelCards, ChannelInteractionEnds, ChannelInteractions, ChannelOutbox, ChannelState, ChannelSurfaces, Enqueued,
    NewInteraction, NewRows, OutboxRow, SurfaceRow, Target,
};

/// The Telegram channel name.
pub(super) fn tg() -> ChannelName {
    ChannelName::parse("telegram").unwrap()
}

/// Another channel name.
pub(super) fn ch(name: &str) -> ChannelName {
    ChannelName::parse(name).unwrap()
}

/// A Telegram place from a chat id and a thread id.
pub(super) fn at(chat: i64, thread: i64) -> SurfaceRef {
    SurfaceRef { channel: tg(), area: AreaId::from_number(chat), thread: ThreadId::from_number(thread) }
}

/// A Telegram message at a place, from a chat id, a thread id and a message id.
pub(super) fn mref(chat: i64, thread: i64, message: i64) -> MessageRef {
    MessageRef { surface: at(chat, thread), id: MessageId::from_number(message) }
}

/// A surface row at a Telegram place, with the title `t`.
pub(super) fn srow(chat: i64, thread: i64) -> SurfaceRow {
    SurfaceRow { surface: at(chat, thread), title: "t".to_owned(), closed: false, created_at: 1, recreate_ok_at: 0 }
}

/// A Telegram outbox target. A zero id is absent.
pub(super) fn to(chat: i64, thread: i64) -> Target {
    let area = (chat != 0).then(|| AreaId::from_number(chat));
    Target { channel: tg(), area, thread: (thread != 0).then(|| ThreadId::from_number(thread)) }
}

/// Queues rows in the Telegram channel.
pub(super) fn enq(
    store: &SqliteStore,
    task: &str,
    kind: &str,
    chunks: &[Outgoing],
    key: Option<&str>,
    alert: bool,
    now_ms: i64,
) -> Result<Enqueued, AppError> {
    enq_in(store, &tg(), task, &NewRows { kind, chunks, key, alert }, now_ms)
}

fn enq_in(
    store: &SqliteStore,
    channel: &ChannelName,
    task: &str,
    rows: &NewRows<'_>,
    now_ms: i64,
) -> Result<Enqueued, AppError> {
    store.outbox_enqueue(channel, task, rows, now_ms)
}

/// The Telegram cursor as a number. None stored reads as 0.
pub(super) fn offset(store: &SqliteStore) -> i64 {
    store.cursor(&tg()).unwrap().map_or(0, |t| t.parse().unwrap())
}

/// Saves a Telegram cursor.
pub(super) fn set_offset(store: &SqliteStore, next: i64) {
    store.set_cursor(&tg(), &next.to_string()).unwrap();
}

/// The chat and thread of an outbox row as numbers. An absent id is 0.
pub(super) fn chat_thread(row: &OutboxRow) -> (i64, i64) {
    let num = |t: Option<&str>| t.map_or(0, |t| t.parse().unwrap());
    (num(row.area.as_ref().map(AreaId::as_str)), num(row.thread.as_ref().map(ThreadId::as_str)))
}

fn one(text: &str) -> [Outgoing; 1] {
    [Outgoing::new(text)]
}

#[test]
fn two_channels_queue_the_same_event_key_and_one_channel_dedups_it() {
    let s = scratch("port-key");
    let (store, a) = open(&s);
    let chunks = one("x");
    let rows = |key| NewRows { kind: "message", chunks: &chunks, key: Some(key), alert: false };
    let (chat_a, chat_b) = (ch("chat-a"), ch("chat-b"));
    assert_eq!(enq_in(&store, &chat_a, &a, &rows("reply:1"), 1).unwrap().ids.len(), 1);
    assert_eq!(enq_in(&store, &chat_b, &a, &rows("reply:1"), 2).unwrap().ids.len(), 1, "another channel");
    assert!(enq_in(&store, &chat_a, &a, &rows("reply:1"), 3).unwrap().ids.is_empty(), "same channel");
    assert_eq!(store.outbox_queued(&chat_a, &a).unwrap(), 1);
    assert_eq!(store.outbox_queued(&chat_b, &a).unwrap(), 1);
    assert_eq!(store.outbox_heads_due(&chat_b, 10).unwrap().len(), 1);
    assert!(store.outbox_heads_due(&tg(), 10).unwrap().is_empty());
}

#[test]
fn a_surface_belongs_to_its_channel_and_a_thread_finds_its_task_per_channel() {
    let s = scratch("port-surface");
    let (store, a) = open(&s);
    let chat_a = ch("chat-a");
    let place_a = SurfaceRef { channel: chat_a.clone(), ..at(22, 7) };
    store.save_surface(&a, &SurfaceRow { surface: place_a.clone(), ..srow(22, 7) }, 1).unwrap();
    assert!(store.surface(&chat_a, &a).unwrap().is_some());
    assert_eq!(store.surface(&ch("chat-b"), &a).unwrap(), None);
    assert_eq!(store.surface_thread(&ch("chat-b"), &a).unwrap(), None);
    assert_eq!(store.surface_thread(&chat_a, &a).unwrap(), Some(place_a.clone()));
    assert_eq!(store.task_of_thread(&place_a).unwrap().as_deref(), Some(a.as_str()));
    let same_place_b = SurfaceRef { channel: ch("chat-b"), ..place_a };
    assert_eq!(store.task_of_thread(&same_place_b).unwrap(), None);
    store.forget_surface(&ch("chat-b"), &a).unwrap();
    assert!(store.surface(&chat_a, &a).unwrap().is_some(), "forget is per channel");
}

#[test]
fn the_cursor_and_the_seen_keys_are_per_channel() {
    let s = scratch("port-cursor");
    let (store, _) = open(&s);
    let (chat_a, chat_b) = (ch("chat-a"), ch("chat-b"));
    assert_eq!(store.cursor(&chat_a).unwrap(), None);
    store.set_cursor(&chat_a, "10").unwrap();
    store.set_cursor(&chat_b, "3").unwrap();
    store.set_cursor(&chat_a, "7").unwrap();
    assert_eq!(store.cursor(&chat_a).unwrap().as_deref(), Some("10"));
    assert_eq!(store.cursor(&chat_b).unwrap().as_deref(), Some("3"));
    assert_eq!(store.cursor(&tg()).unwrap(), None);
    assert!(store.seen_insert(&chat_a, "update:1", 1).unwrap(), "new in the first channel");
    assert!(store.seen_insert(&chat_b, "update:1", 2).unwrap(), "the same key is new in another channel");
    assert!(!store.seen_insert(&chat_a, "update:1", 3).unwrap(), "a repeat in one channel is not new");
}

#[test]
fn a_card_of_one_channel_is_not_seen_or_taken_by_another() {
    let s = scratch("cards-channels");
    let (store, task) = open(&s);
    let slack = SurfaceRef { channel: ch("slack"), ..at(5, 7) };
    let id = store.card_create(&task, "run", &slack, "[]", 1).unwrap();
    store.card_set_message(&ch("slack"), id, &MessageId::from_number(90)).unwrap();
    assert_eq!(store.card_latest_open(&tg(), &task, "run").unwrap(), None);
    assert_eq!(store.card(&tg(), id).unwrap(), None);
    assert_eq!(store.card_take(id, &mref(5, 7, 90)).unwrap(), None);
    assert_eq!(store.card_latest_open(&ch("slack"), &task, "run").unwrap().map(|c| c.id), Some(id));
    assert!(store.card_cancel_open(&tg(), &task, "run").unwrap().is_empty());
    let own = MessageRef { surface: slack, id: MessageId::from_number(90) };
    assert_eq!(store.card_take(id, &own).unwrap().map(|c| c.state), Some("used".to_owned()));
}

#[test]
fn an_interaction_of_one_channel_is_not_found_by_another() {
    let s = scratch("interactions-channels");
    let (store, task) = open(&s);
    let (slack, area, thread) = (ch("slack"), AreaId::from_number(5), ThreadId::from_number(7));
    let new = NewInteraction {
        channel: &slack,
        task_id: &task,
        session_id: "s",
        area: Some(&area),
        thread: Some(&thread),
        now_ms: 100,
        expires_at: 1000,
    };
    let id = store.interaction_open_permission(&new, &Outgoing::new("Claude asks"), |id| format!("k{id}")).unwrap();
    assert_eq!(store.interaction_pending_card(&tg(), id).unwrap(), None);
    assert_eq!(store.interaction_pending_card(&slack, id).unwrap(), Some((task.clone(), "s".to_owned(), 100)));
    assert_eq!(store.interaction(&tg(), id).unwrap(), None);
    assert_eq!(store.interaction_expire_due(&tg(), 5000).unwrap(), 0);
    assert_eq!(store.interaction_row_card(&tg(), 1).unwrap(), None);
    assert!(store.interaction_take_ended(&tg(), 5000).unwrap().is_empty());
}

#[test]
fn a_cleared_card_is_never_taken_again_and_a_late_message_keeps_the_mark() {
    let s = scratch("interactions-cleared");
    let (store, task) = open(&s);
    let (area, thread) = (AreaId::from_number(5), ThreadId::from_number(7));
    let chan = tg();
    let new = NewInteraction {
        channel: &chan,
        task_id: &task,
        session_id: "s",
        area: Some(&area),
        thread: Some(&thread),
        now_ms: 100,
        expires_at: 100_000,
    };
    let mk = || store.interaction_open_permission(&new, &Outgoing::new("Claude asks"), |id| format!("k{id}")).unwrap();
    let (shown, unsent) = (mk(), mk());
    store.interaction_set_message(shown, &MessageId::from_number(901)).unwrap();
    assert_eq!(store.interaction_cancel_task(&chan, &task, 200).unwrap(), 2);
    let taken = store.interaction_take_ended(&chan, 300).unwrap();
    assert_eq!(taken.iter().map(|r| (r.id, r.cleared)).collect::<Vec<_>>(), [(shown, false)], "no message, not taken");
    assert!(store.interaction_take_ended(&chan, 301).unwrap().is_empty());
    store.interaction_set_message(shown, &MessageId::from_number(902)).unwrap();
    let row = store.interaction(&chan, shown).unwrap().unwrap();
    assert_eq!((row.cleared, row.message), (true, Some(MessageId::from_number(902))), "set_message keeps the mark");
    assert!(store.interaction_take_ended(&chan, 302).unwrap().is_empty());
    assert_eq!(store.interaction(&chan, unsent).unwrap().unwrap().message, None);
}
