//! The `channel_surfaces` table: one surface per task and channel, and its icon. Times are Unix milliseconds.

use super::SqliteStore;
use super::channel_cols as cols;
use lobstah_core::channel::icon::{Icon, icon_for_task};
use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::surface::SurfaceRef;
use lobstah_core::state::Turn;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, ChannelSurfaces, IconDue, SurfaceRow};
use rusqlite::{OptionalExtension, params};

fn storage<T>(r: rusqlite::Result<T>) -> Result<T, AppError> {
    r.map_err(|_| AppError::Storage)
}

/// The SQL form of `icon_for`. Test `the_icon_sql_and_the_core_rule_agree` keeps them equal.
fn wanted_icon_sql() -> String {
    format!(
        "CASE WHEN t.starred_at IS NOT NULL THEN {star} ELSE CASE t.lifecycle WHEN '{done}' THEN {d} WHEN '{arch}' THEN {d}
           WHEN '{open}' THEN CASE t.turn WHEN '{q}' THEN {n} WHEN '{p}' THEN {n} WHEN '{e}' THEN {e_c}
             WHEN '{w}' THEN {w_c} WHEN '{wait}' THEN {def} WHEN '{new}' THEN {def} END END END",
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
        star = Icon::Star.code(),
    )
}

impl ChannelSurfaces for SqliteStore {
    fn surface(&self, channel: &ChannelName, task_id: &str) -> Result<Option<SurfaceRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT area_ref, thread_ref, current_title, closed, created_at, recreate_ok_at
                   FROM channel_surfaces WHERE task_id = ?1 AND channel = ?2";
        let found = conn.query_row(sql, params![task_id, channel.as_str()], |r| {
            Ok(SurfaceRow {
                surface: cols::surface(r, channel, 0)?,
                title: r.get(2)?,
                closed: r.get::<_, i64>(3)? != 0,
                created_at: r.get(4)?,
                recreate_ok_at: r.get(5)?,
            })
        });
        storage(found.optional())
    }

    fn surface_thread(&self, channel: &ChannelName, task_id: &str) -> Result<Option<SurfaceRef>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql =
            "SELECT area_ref, thread_ref FROM channel_surfaces WHERE task_id = ?1 AND channel = ?2 AND closed = 0";
        storage(conn.query_row(sql, params![task_id, channel.as_str()], |r| cols::surface(r, channel, 0)).optional())
    }

    fn task_of_thread(&self, at: &SurfaceRef) -> Result<Option<String>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "SELECT task_id FROM channel_surfaces WHERE channel = ?1 AND area_ref = ?2 AND thread_ref = ?3";
        let args = params![at.channel.as_str(), at.area.as_str(), at.thread.as_str()];
        storage(conn.query_row(sql, args, |r| r.get(0)).optional())
    }

    fn save_surface(&self, task_id: &str, row: &SurfaceRow, now_ms: i64) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_surfaces
                   (task_id, channel, area_ref, thread_ref, current_title, closed, recreate_ok_at, created_at, updated_at)
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                   ON CONFLICT(task_id, channel) DO UPDATE SET area_ref = excluded.area_ref, thread_ref = excluded.thread_ref,
                   current_title = excluded.current_title, closed = excluded.closed,
                   recreate_ok_at = excluded.recreate_ok_at, created_at = excluded.created_at,
                   updated_at = excluded.updated_at, icon = 0";
        let at = &row.surface;
        let args = params![
            task_id,
            at.channel.as_str(),
            at.area.as_str(),
            at.thread.as_str(),
            row.title,
            i64::from(row.closed),
            row.recreate_ok_at,
            row.created_at,
            now_ms
        ];
        storage(conn.execute(sql, args)).map(|_| ())
    }

    fn adopt_surface(&self, task_id: &str, at: &SurfaceRef, now_ms: i64) -> Result<bool, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "INSERT INTO channel_surfaces
                   (task_id, channel, area_ref, thread_ref, current_title, closed, recreate_ok_at, created_at, updated_at)
                   SELECT ?1, ?2, ?3, ?4, '', 0, 0, ?5, ?5
                   WHERE NOT EXISTS (SELECT 1 FROM channel_surfaces WHERE channel = ?2 AND area_ref = ?3 AND thread_ref = ?4)
                   ON CONFLICT(task_id, channel) DO NOTHING";
        let args = params![task_id, at.channel.as_str(), at.area.as_str(), at.thread.as_str(), now_ms];
        Ok(storage(conn.execute(sql, args))? > 0)
    }

    fn forget_surface(&self, channel: &ChannelName, task_id: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "DELETE FROM channel_surfaces WHERE task_id = ?1 AND channel = ?2";
        storage(conn.execute(sql, params![task_id, channel.as_str()])).map(|_| ())
    }

    fn set_surface_title(
        &self,
        channel: &ChannelName,
        task_id: &str,
        title: &str,
        now_ms: i64,
    ) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_surfaces SET current_title = ?1, updated_at = ?2 WHERE task_id = ?3 AND channel = ?4";
        storage(conn.execute(sql, params![title, now_ms, task_id, channel.as_str()])).map(|_| ())
    }

    fn set_surface_closed(
        &self,
        channel: &ChannelName,
        task_id: &str,
        closed: bool,
        now_ms: i64,
    ) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = "UPDATE channel_surfaces SET closed = ?1, updated_at = ?2 WHERE task_id = ?3 AND channel = ?4";
        storage(conn.execute(sql, params![i64::from(closed), now_ms, task_id, channel.as_str()])).map(|_| ())
    }

    fn set_surface_recreate_ok_at(
        &self,
        channel: &ChannelName,
        task_id: &str,
        at_ms: i64,
        now_ms: i64,
    ) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql =
            "UPDATE channel_surfaces SET recreate_ok_at = ?1, updated_at = ?2 WHERE task_id = ?3 AND channel = ?4";
        storage(conn.execute(sql, params![at_ms, now_ms, task_id, channel.as_str()])).map(|_| ())
    }

    fn task_title(&self, task_id: &str) -> Result<Option<(String, String)>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let found = conn.query_row("SELECT title, lifecycle FROM tasks WHERE id = ?1", [task_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        });
        storage(found.optional())
    }

    fn surfaces_working(&self, channel: &ChannelName, limit: usize) -> Result<Vec<SurfaceRef>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        // The SQL repeats `lobstah_core::channel::typing::shows_activity`. Test `the_sql_and_shows_activity_agree`.
        let sql = "SELECT tt.area_ref, tt.thread_ref FROM tasks t JOIN channel_surfaces tt ON tt.task_id = t.id
                   WHERE tt.channel = ?2 AND t.lifecycle = 'OPEN' AND tt.closed = 0
                     AND (t.runtime = 'STARTING' OR (t.runtime = 'LIVE' AND t.turn = 'WORKING'))
                   ORDER BY t.id LIMIT ?1";
        let mut stmt = storage(conn.prepare(sql))?; // no-mut: query_map needs &mut
        let max = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = storage(stmt.query_map(params![max, channel.as_str()], |r| cols::surface(r, channel, 0)))?;
        storage(rows.collect())
    }

    fn icons_due(&self, channel: &ChannelName, limit: usize) -> Result<Vec<IconDue>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let sql = format!(
            "SELECT tt.task_id, tt.area_ref, tt.thread_ref, t.lifecycle, t.turn, tt.icon, t.starred_at IS NOT NULL
             FROM tasks t JOIN channel_surfaces tt ON tt.task_id = t.id
             WHERE tt.channel = ?2 AND tt.closed = 0 AND tt.icon <> ({}) ORDER BY t.id LIMIT ?1",
            wanted_icon_sql()
        );
        let mut stmt = storage(conn.prepare(&sql))?; // no-mut: query_map needs &mut
        let max = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = storage(stmt.query_map(params![max, channel.as_str()], |r| {
            let (task, at) = (r.get::<_, String>(0)?, cols::surface(r, channel, 1)?);
            Ok((task, at, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?, r.get::<_, bool>(6)?))
        }))?;
        let mut due = Vec::new(); // no-mut: filled row by row
        for row in rows {
            let (task_id, surface, life, turn, stored, starred) = storage(row)?;
            let (Some(l), Some(t)) = (Lifecycle::parse(&life), Turn::parse(&turn)) else { continue };
            let want = icon_for_task(starred, l, t);
            if want.code() != stored {
                due.push(IconDue { task_id, surface, icon: want, unknown: stored == 0 });
            }
        }
        Ok(due)
    }

    fn set_icon(&self, channel: &ChannelName, task_id: &str, icon: Icon) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = super::write_tx::write_tx(&conn)?;
        let sql = "UPDATE channel_surfaces SET icon = ?3 WHERE task_id = ?1 AND channel = ?2";
        storage(tx.execute(sql, params![task_id, channel.as_str(), icon.code()]))?;
        storage(tx.commit())
    }
}
