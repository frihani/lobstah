//! The `channel_state` table: the next update offset, one row per channel (here `telegram`). A write never lowers it.

use super::SqliteStore;
use lobstah_tasks::AppError;
use rusqlite::OptionalExtension;

/// A topic whose icon is out of date: task id, chat id, thread id, the wanted icon, and true when the stored icon is
/// not known.
type IconDue = (String, i64, i64, lobstah_core::telegram::icon::Icon, bool);

impl SqliteStore {
    /// True when a General message row that starts with `prefix` was queued at or after `since_ms`, in any state.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_row_since(&self, prefix: &str, since_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT 1 FROM channel_outbox WHERE task_id IS NULL AND kind = 'message' AND created_at >= ?2
                   AND substr(text, 1, length(?1)) = ?1 LIMIT 1";
        let found = conn.query_row(sql, rusqlite::params![prefix, since_ms], |_| Ok(())).optional();
        found.map(|r| r.is_some()).map_err(|_| AppError::Storage)
    }

    /// Chat id and thread id of the open topics whose task shows the typing indicator, at most `limit`, by task id.
    /// The SQL repeats `lobstah_core::telegram::typing::shows_activity`. Test `the_sql_and_shows_activity_agree` keeps them equal.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_topics_working(&self, limit: usize) -> Result<Vec<(i64, i64)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT tt.area_ref, tt.thread_ref FROM tasks t JOIN channel_surfaces tt ON tt.task_id = t.id
                   WHERE t.lifecycle = 'OPEN' AND tt.closed = 0
                     AND (t.runtime = 'STARTING' OR (t.runtime = 'LIVE' AND t.turn = 'WORKING'))
                   ORDER BY t.id LIMIT ?1";
        let mut stmt = conn.prepare(sql).map_err(|_| AppError::Storage)?; // no-mut: query_map needs &mut
        let rows = stmt
            .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |r| Ok((refs::col(r, 0)?, refs::col(r, 1)?)))
            .map_err(|_| AppError::Storage)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|_| AppError::Storage)
    }

    /// The open topics whose stored icon differs from the icon their task wants, by task id, at most `limit`: task
    /// id, chat id, thread id, the wanted icon and whether the stored icon is not known. A closed topic is never read.
    /// The SQL repeats `lobstah_core::telegram::icon::icon_for`. Test `the_icon_sql_and_the_core_rule_agree` keeps them equal.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_icons_due(&self, limit: usize) -> Result<Vec<IconDue>, AppError> {
        use lobstah_core::state::Turn;
        use lobstah_core::task::Lifecycle;
        use lobstah_core::telegram::icon::Icon;
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let wanted = format!(
            "CASE t.lifecycle WHEN '{done}' THEN {d} WHEN '{arch}' THEN {d}
               WHEN '{open}' THEN CASE t.turn WHEN '{q}' THEN {n} WHEN '{p}' THEN {n} WHEN '{e}' THEN {e_c}
                 WHEN '{w}' THEN {w_c} WHEN '{wait}' THEN {def} WHEN '{new}' THEN {def} END END",
            done = Lifecycle::Done.as_str(),
            arch = Lifecycle::Archived.as_str(),
            open = Lifecycle::Open.as_str(),
            q = Turn::Question.as_str(),
            p = Turn::Permission.as_str(),
            e = Turn::Error.as_str(),
            w = Turn::Working.as_str(),
            wait = Turn::Waiting.as_str(),
            new = Turn::New.as_str(),
            d = Icon::Done.code(),
            n = Icon::NeedsYou.code(),
            e_c = Icon::Error.code(),
            w_c = Icon::Working.code(),
            def = Icon::Default.code(),
        );
        let sql = format!(
            "SELECT tt.task_id, tt.area_ref, tt.thread_ref, t.lifecycle, t.turn, tt.icon
             FROM tasks t JOIN channel_surfaces tt ON tt.task_id = t.id
             WHERE tt.closed = 0 AND tt.icon <> ({wanted}) ORDER BY t.id LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql).map_err(|_| AppError::Storage)?; // no-mut: query_map needs &mut
        let rows = stmt
            .query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |r| {
                let ids = (r.get::<_, String>(0)?, refs::col(r, 1)?, refs::col(r, 2)?);
                Ok((ids, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?))
            })
            .map_err(|_| AppError::Storage)?;
        let mut due = Vec::new(); // no-mut: filled row by row
        for row in rows {
            let ((task, chat, thread), life, turn, stored) = row.map_err(|_| AppError::Storage)?;
            let (Some(l), Some(t)) = (Lifecycle::parse(&life), Turn::parse(&turn)) else { continue };
            let want = lobstah_core::telegram::icon::icon_for(l, t);
            if want.code() != stored {
                due.push((task, chat, thread, want, stored == 0));
            }
        }
        Ok(due)
    }

    /// Records the icon last set on the topic of a task. A task without a topic changes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_icon_set(&self, task_id: &str, icon: lobstah_core::telegram::icon::Icon) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = super::write_tx::write_tx(&conn)?;
        tx.execute("UPDATE channel_surfaces SET icon = ?2 WHERE task_id = ?1", rusqlite::params![task_id, icon.code()])
            .map_err(|_| AppError::Storage)?;
        tx.commit().map_err(|_| AppError::Storage)
    }

    /// The stored next offset, or 0 when none is stored yet.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_offset(&self) -> Result<i64, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.query_row("SELECT cursor FROM channel_state WHERE channel = 'telegram'", [], |r| refs::col(r, 0))
            .optional()
            .map(|v| v.unwrap_or(0))
            .map_err(|_| AppError::Storage)
    }

    /// Stores `next` when it is higher than the stored value. A lower value changes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn set_telegram_offset(&self, next: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.execute(
            "INSERT INTO channel_state (channel, cursor) VALUES ('telegram', ?1)
             ON CONFLICT(channel) DO UPDATE SET cursor = CASE
               WHEN CAST(excluded.cursor AS INTEGER) > CAST(cursor AS INTEGER) THEN excluded.cursor ELSE cursor END",
            [next.to_string()],
        )
        .map(|_| ())
        .map_err(|_| AppError::Storage)
    }
}

use super::refs::{self, Opt, Ref};
use lobstah_core::telegram::Outgoing;
use rusqlite::params;

impl SqliteStore {
    /// The task whose topic has this chat and thread id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_task_of_thread(&self, chat_id: i64, thread_id: i64) -> Result<Option<String>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT task_id FROM channel_surfaces WHERE area_ref = ?1 AND thread_ref = ?2";
        conn.query_row(sql, params![Ref(chat_id), Ref(thread_id)], |r| r.get(0))
            .optional()
            .map_err(|_| AppError::Storage)
    }

    /// Queues one silent-by-default reply for a chat and thread. The row has no task, so a delete removes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn telegram_enqueue_direct(
        &self,
        chat_id: i64,
        thread_id: i64,
        text: &Outgoing,
        now_ms: i64,
    ) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_outbox (task_id, kind, text, area_ref, thread_ref, created_at)
                   VALUES (NULL, 'message', ?1, ?2, ?3, ?4)";
        conn.execute(sql, params![text.as_str(), Opt(chat_id), Opt(thread_id), now_ms])
            .map(|_| ())
            .map_err(|_| AppError::Storage)
    }
}
