//! Telegram places and outbox rows: the neutral store rows to and from the numbers the Bot API uses.

use lobstah_core::channel::ids::{AreaId, ThreadId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{CardRow, InteractionRow, OutboxRow, Target};
use lobstah_telegram::{RowKind, ids};

use crate::telegram_card::Tap;

/// The area and thread of a chat and a thread. A zero id is absent.
pub(crate) fn place(chat_id: i64, thread_id: i64) -> (Option<AreaId>, Option<ThreadId>) {
    (ids::area_opt(chat_id), ids::thread_opt(thread_id))
}

/// The message of a tap, in the place of a card. Only the chat id and the message id come from the tap.
pub(crate) fn tapped(chat_id: i64, thread: &ThreadId, message_id: i64) -> MessageRef {
    let surface = SurfaceRef { channel: ids::CHANNEL, area: ids::area(chat_id), thread: thread.clone() };
    MessageRef { surface, id: ids::message(message_id) }
}

/// True when the card is open at the place and message of the tap. An id that is not a number never matches.
pub(crate) fn card_here(card: &CardRow, tap: &Tap) -> bool {
    ids::ids_of(&card.surface).is_some_and(|(chat, thread)| chat == tap.chat_id && Some(thread) == tap.thread_id)
        && card.message.as_ref().and_then(ids::message_id) == Some(tap.message_id)
}

/// True when the interaction card is at the place and message of the tap. A cleared card never matches.
pub(crate) fn interaction_here(row: &InteractionRow, tap: &Tap) -> bool {
    let chat = ids::chat_id_or_zero(row.area.as_ref());
    let thread = ids::thread_id_or_zero(row.thread.as_ref());
    !row.cleared
        && chat == Some(tap.chat_id)
        && thread.is_some()
        && thread == tap.thread_id
        && row.message.as_ref().and_then(ids::message_id) == Some(tap.message_id)
}

/// The topic id of a card, when it is a number.
pub(crate) fn card_thread(card: &CardRow) -> Option<i64> {
    ids::thread_id(&card.surface.thread)
}

/// The topic id of an interaction card: 0 for the top level, `None` when it is not a number.
pub(crate) fn interaction_thread(row: &InteractionRow) -> Option<i64> {
    ids::thread_id_or_zero(row.thread.as_ref())
}

/// The chat id and message id of a card that shows a message, when both are numbers.
pub(crate) fn card_shown(card: &CardRow) -> Option<(i64, i64)> {
    Some((ids::chat_id(&card.surface.area)?, ids::message_id(card.message.as_ref()?)?))
}

/// The Telegram place of a chat and a thread. Thread 0 is the top level.
pub(crate) fn target(chat_id: i64, thread_id: i64) -> Target {
    Target { channel: ids::CHANNEL, area: ids::area_opt(chat_id), thread: ids::thread_opt(thread_id) }
}

/// A row of an unknown kind gives `Ok(None)`. A row whose ids are not numbers gives `Err` with its id.
pub(crate) fn row_of(r: OutboxRow) -> Result<Option<lobstah_telegram::OutboxRow>, i64> {
    let Some(chat_id) = ids::chat_id_or_zero(r.area.as_ref()) else { return Err(r.id) };
    let Some(thread_id) = ids::thread_id_or_zero(r.thread.as_ref()) else { return Err(r.id) };
    Ok(RowKind::parse(&r.kind).map(|kind| lobstah_telegram::OutboxRow {
        id: r.id,
        task_id: r.task_id,
        chat_id,
        thread_id,
        step: r.step,
        group_id: r.group_id,
        kind,
        text: r.text,
        alert: r.alert,
        attempts: r.attempts,
        created_at_ms: r.created_at,
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lobstah_core::channel::Outgoing;
    use lobstah_core::channel::ids::AreaId;
    use lobstah_database::SqliteStore;
    use lobstah_tasks::{ChannelOutbox, Target};
    use lobstah_telegram::OutboxStore;

    use super::*;
    use crate::telegram_outbox::Db;
    use crate::testdir::TestDir;

    fn db(dir: &TestDir) -> Db {
        let store = SqliteStore::open(&dir.0.join("state.db")).unwrap();
        Db { store: Arc::new(store), chat_id: 5 }
    }

    fn queue(db: &Db, area: Option<&str>) {
        let to = Target { channel: ids::CHANNEL, area: area.map(|a| AreaId::parse(a).unwrap()), thread: None };
        db.store.outbox_enqueue_direct(&to, &Outgoing::new("hi"), 1).unwrap();
    }

    #[test]
    fn a_head_row_with_a_non_numeric_area_is_a_store_fault_and_stays_queued() {
        let dir = TestDir::new();
        let db = db(&dir);
        queue(&db, Some("C0123ABC"));
        assert!(db.heads_due(10).is_err());
        assert_eq!(db.next_due().unwrap(), Some(0), "the row stays queued");
    }

    #[test]
    fn a_head_row_with_an_absent_thread_has_thread_zero() {
        let dir = TestDir::new();
        let db = db(&dir);
        queue(&db, Some("-100"));
        let rows = db.heads_due(10).unwrap();
        assert_eq!((rows.len(), rows[0].chat_id, rows[0].thread_id), (1, -100, 0));
    }
}

#[cfg(test)]
mod here_tests {
    use super::*;

    fn row(cleared: bool) -> InteractionRow {
        InteractionRow {
            id: 4,
            task_id: "t".to_owned(),
            session_id: "s".to_owned(),
            kind: "permission".to_owned(),
            state: "pending".to_owned(),
            answer: None,
            area: ids::area_opt(9),
            thread: ids::thread_opt(3),
            message: Some(ids::message(77)),
            cleared,
            expires_at: 1000,
        }
    }

    #[test]
    fn a_cleared_card_never_matches_a_tap_and_a_bad_id_never_matches() {
        let tap = Tap { chat_id: 9, thread_id: Some(3), message_id: 77 };
        assert!(interaction_here(&row(false), &tap));
        assert!(!interaction_here(&row(true), &tap));
        let bad = InteractionRow { message: lobstah_core::channel::ids::MessageId::parse("x").ok(), ..row(false) };
        assert!(!interaction_here(&bad, &tap));
    }
}
