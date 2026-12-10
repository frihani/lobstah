//! The `channel_outbox` table (TELEGRAM_PLAN slice T3). The outbox holds redacted text only:
//! every write takes an [`Outgoing`]. Times are Unix milliseconds. The table cascades with the task.

use super::SqliteStore;
use super::channel_cols as cols;
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::{AreaId, ChannelName, ThreadId};
use lobstah_tasks::{AppError, ChannelOutbox, Enqueued, NewRows, OutboxRow, RowCard, Target};
use rusqlite::{OptionalExtension, params};

/// The most queued messages one task keeps (SPEC 81.4 rule 4). A message is one group of chunk rows.
/// A full queue drops its oldest whole message of plain text. A topic-state row is never dropped for the cap.
pub const OUTBOX_CAP_PER_TASK: usize = 200;
/// The most sent rows kept per channel, for the event key check.
const SENT_KEPT: i64 = 100;

fn storage<T>(r: rusqlite::Result<T>) -> Result<T, AppError> {
    r.map_err(|_| AppError::Storage)
}

const ROW: &str = "SELECT id, task_id, group_id, kind, text, alert, attempts, created_at, area_ref, thread_ref, step
                   FROM channel_outbox";

/// One head per task, and every farewell row is its own head.
const HEAD_KEY: &str = "coalesce(task_id, 'f' || id)";

/// The text a target area or thread binds as: the empty text for none.
fn area_text(a: Option<&AreaId>) -> &str {
    a.map_or("", AreaId::as_str)
}

fn thread_text(t: Option<&ThreadId>) -> &str {
    t.map_or("", ThreadId::as_str)
}

/// Drops the oldest whole messages of plain text over the cap. Returns the ids of the rows removed.
fn drop_over_cap(tx: &rusqlite::Transaction<'_>, channel: &str, task_id: &str) -> Result<Vec<i64>, AppError> {
    let cap = i64::try_from(OUTBOX_CAP_PER_TASK).unwrap_or(i64::MAX);
    let sql = "SELECT group_id FROM channel_outbox
               WHERE channel = ?3 AND task_id = ?1 AND state = 'queued' AND kind = 'message'
               GROUP BY group_id ORDER BY group_id DESC LIMIT -1 OFFSET ?2";
    // no-mut: query_map needs &mut
    let mut stmt = storage(tx.prepare(sql))?;
    let groups: Vec<i64> = storage(storage(stmt.query_map(params![task_id, cap, channel], |r| r.get(0)))?.collect())?;
    drop(stmt);
    let mut gone = Vec::new(); // no-mut: filled per group
    for g in groups {
        // no-mut: query_map needs &mut
        let mut ids = storage(tx.prepare(
            "SELECT id FROM channel_outbox
             WHERE channel = ?3 AND task_id = ?1 AND group_id = ?2 AND kind = 'message' AND state = 'queued'",
        ))?;
        let found: Vec<i64> = storage(storage(ids.query_map(params![task_id, g, channel], |r| r.get(0)))?.collect())?;
        drop(ids);
        storage(tx.execute(
            "DELETE FROM channel_outbox
             WHERE channel = ?3 AND task_id = ?1 AND group_id = ?2 AND kind = 'message' AND state = 'queued'",
            params![task_id, g, channel],
        ))?;
        gone.extend(found);
    }
    Ok(gone)
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<OutboxRow> {
    Ok(OutboxRow {
        id: r.get(0)?,
        task_id: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
        area: cols::area_opt(r, 8)?,
        thread: cols::thread_opt(r, 9)?,
        step: u32::try_from(r.get::<_, i64>(10)?).unwrap_or(0),
        group_id: r.get(2)?,
        kind: r.get(3)?,
        text: r.get(4)?,
        alert: r.get::<_, i64>(5)? != 0,
        attempts: u32::try_from(r.get::<_, i64>(6)?).unwrap_or(u32::MAX),
        created_at: r.get(7)?,
    })
}

impl ChannelOutbox for SqliteStore {
    fn outbox_enqueue(
        &self,
        channel: &ChannelName,
        task_id: &str,
        rows: &NewRows<'_>,
        now_ms: i64,
    ) -> Result<Enqueued, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = super::write_tx::write_tx(&conn)?;
        let name = channel.as_str();
        if let Some(k) = rows.key {
            let sql = "SELECT id FROM channel_outbox WHERE channel = ?1 AND event_key = ?2";
            let used: Option<i64> = storage(tx.query_row(sql, params![name, k], |r| r.get(0)).optional())?;
            if used.is_some() {
                return Ok(Enqueued::default());
            }
        }
        let mut out = Enqueued::default(); // no-mut: filled row by row
        for (i, chunk) in rows.chunks.iter().enumerate() {
            let key = if i == 0 { rows.key } else { None };
            let sql = "INSERT INTO channel_outbox (task_id, channel, kind, text, event_key, alert, created_at)
                       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
            let args = params![task_id, name, rows.kind, chunk.as_str(), key, i64::from(rows.alert), now_ms];
            storage(tx.execute(sql, args))?;
            let id = tx.last_insert_rowid();
            let group = out.ids.first().copied().unwrap_or(id);
            storage(tx.execute("UPDATE channel_outbox SET group_id = ?1 WHERE id = ?2", [group, id]))?;
            out.ids.push(id);
        }
        out.dropped = drop_over_cap(&tx, name, task_id)?;
        storage(tx.commit())?;
        Ok(out)
    }

    fn outbox_enqueue_direct(&self, to: &Target, text: &Outgoing, now_ms: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_outbox (task_id, channel, kind, text, area_ref, thread_ref, created_at)
                   VALUES (NULL, ?1, 'message', ?2, ?3, ?4, ?5)";
        let args = params![
            to.channel.as_str(),
            text.as_str(),
            area_text(to.area.as_ref()),
            thread_text(to.thread.as_ref()),
            now_ms
        ];
        storage(conn.execute(sql, args)).map(|_| ())
    }

    fn outbox_enqueue_card(
        &self,
        to: &Target,
        text: &Outgoing,
        keyboard: &str,
        card_id: i64,
        now_ms: i64,
    ) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_outbox
                   (task_id, channel, kind, text, area_ref, thread_ref, keyboard, card_id, created_at)
                   VALUES (NULL, ?1, 'message', ?2, ?3, ?4, ?5, ?6, ?7)";
        let args = params![
            to.channel.as_str(),
            text.as_str(),
            area_text(to.area.as_ref()),
            thread_text(to.thread.as_ref()),
            keyboard,
            card_id,
            now_ms
        ];
        storage(conn.execute(sql, args)).map(|_| ())
    }

    fn outbox_queue_farewell(
        &self,
        channel: &ChannelName,
        task_id: &str,
        title: &Outgoing,
        now_ms: i64,
    ) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT OR IGNORE INTO channel_outbox
                   (task_id, channel, kind, text, event_key, area_ref, thread_ref, created_at)
                   SELECT NULL, ?4, 'farewell', ?2, 'farewell:' || area_ref || ':' || thread_ref,
                          area_ref, thread_ref, ?3
                   FROM channel_surfaces WHERE task_id = ?1 AND channel = ?4";
        let n = storage(conn.execute(sql, params![task_id, title.as_str(), now_ms, channel.as_str()]))?;
        Ok(n > 0)
    }

    fn outbox_heads_due(&self, channel: &ChannelName, now_ms: i64) -> Result<Vec<OutboxRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "{ROW} WHERE channel = ?2 AND state = 'queued' AND next_try_at <= ?1 AND id IN
             (SELECT min(id) FROM channel_outbox WHERE channel = ?2 AND state = 'queued' GROUP BY {HEAD_KEY})
             ORDER BY id"
        );
        // no-mut: query_map needs &mut
        let mut stmt = storage(conn.prepare(&sql))?;
        storage(storage(stmt.query_map(params![now_ms, channel.as_str()], row))?.collect())
    }

    fn outbox_next_due(&self, channel: &ChannelName) -> Result<Option<i64>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "SELECT min(next_try_at) FROM channel_outbox WHERE channel = ?1 AND state = 'queued' AND id IN
             (SELECT min(id) FROM channel_outbox WHERE channel = ?1 AND state = 'queued' GROUP BY {HEAD_KEY})"
        );
        storage(conn.query_row(&sql, [channel.as_str()], |r| r.get::<_, Option<i64>>(0)))
    }

    fn outbox_mark_sent(&self, channel: &ChannelName, id: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let name = channel.as_str();
        storage(
            conn.execute("UPDATE channel_outbox SET state = 'sent' WHERE id = ?1 AND channel = ?2", params![id, name]),
        )?;
        let prune = "DELETE FROM channel_outbox WHERE channel = ?2 AND state = 'sent' AND id <=
                     (SELECT max(id) FROM channel_outbox WHERE channel = ?2 AND state = 'sent') - ?1";
        storage(conn.execute(prune, params![SENT_KEPT, name])).map(|_| ())
    }

    fn outbox_retry(&self, channel: &ChannelName, id: i64, attempts: u32, next_try_ms: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_outbox SET attempts = ?1, next_try_at = ?2 WHERE id = ?3 AND channel = ?4";
        storage(conn.execute(sql, params![i64::from(attempts), next_try_ms, id, channel.as_str()])).map(|_| ())
    }

    fn set_outbox_step(&self, channel: &ChannelName, id: i64, step: u32) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_outbox SET step = ?1 WHERE id = ?2 AND channel = ?3";
        storage(conn.execute(sql, params![i64::from(step), id, channel.as_str()])).map(|_| ())
    }

    fn outbox_drop(&self, channel: &ChannelName, id: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "DELETE FROM channel_outbox WHERE id = ?1 AND channel = ?2 AND state = 'queued'";
        storage(conn.execute(sql, params![id, channel.as_str()])).map(|_| ())
    }

    fn outbox_drop_group(&self, channel: &ChannelName, task_id: &str, group_id: i64) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "DELETE FROM channel_outbox
                   WHERE channel = ?3 AND task_id = ?1 AND group_id = ?2 AND state = 'queued'";
        storage(conn.execute(sql, params![task_id, group_id, channel.as_str()]))
    }

    fn outbox_queued(&self, channel: &ChannelName, task_id: &str) -> Result<usize, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT count(*) FROM channel_outbox WHERE channel = ?2 AND task_id = ?1 AND state = 'queued'";
        let n: i64 = storage(conn.query_row(sql, params![task_id, channel.as_str()], |r| r.get(0)))?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    fn outbox_row_card(&self, channel: &ChannelName, row_id: i64) -> Result<Option<RowCard>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT card_id, keyboard FROM channel_outbox
                   WHERE id = ?1 AND channel = ?2 AND card_id IS NOT NULL AND keyboard IS NOT NULL";
        let found = conn
            .query_row(sql, params![row_id, channel.as_str()], |r| {
                Ok(RowCard { card_id: r.get(0)?, keyboard: r.get(1)? })
            })
            .optional();
        storage(found)
    }

    fn outbox_row_since(&self, channel: &ChannelName, prefix: &str, since_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT 1 FROM channel_outbox WHERE channel = ?3 AND task_id IS NULL AND kind = 'message'
                   AND created_at >= ?2 AND substr(text, 1, length(?1)) = ?1 LIMIT 1";
        let found = conn.query_row(sql, params![prefix, since_ms, channel.as_str()], |_| Ok(())).optional();
        storage(found).map(|r| r.is_some())
    }
}
