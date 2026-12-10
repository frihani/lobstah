//! Telegram places and outbox rows: the neutral store rows to and from the numbers the Bot API uses.

use lobstah_tasks::{OutboxRow, Target};
use lobstah_telegram::{RowKind, ids};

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
