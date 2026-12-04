//! Row mapping for the `tasks` table: the column list, reading a row, and the one insert statement.

use lobstah_core::ids::{ClaudeSessionId, IdError, RuntimeId, SessionName, ShortId, TaskId};
use lobstah_core::state::{Recovery, Runtime, Turn};
use lobstah_core::task::Lifecycle;
use lobstah_tasks::TaskRecord;
use rusqlite::{Connection, Row, params};

pub(super) const COLUMNS: &str = "id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, \
                       claude_session_id, tmux_session, created_at, updated_at, runtime_id, completed_at, recovery, claude_started, launch_args, provisional";

/// Reads a column and checks it. A stored value that fails the check is an error, like an unknown state name.
fn parsed<T>(r: &Row<'_>, at: usize, parse: fn(&str) -> Result<T, IdError>) -> rusqlite::Result<T> {
    parse(&r.get::<_, String>(at)?).map_err(|_| rusqlite::Error::InvalidQuery)
}

/// Rows from before the runtime id existed hold an empty text, which means no runtime id.
fn runtime_id(r: &Row<'_>) -> rusqlite::Result<Option<RuntimeId>> {
    let raw: String = r.get(13)?;
    if raw.is_empty() { Ok(None) } else { RuntimeId::parse(&raw).map(Some).map_err(|_| rusqlite::Error::InvalidQuery) }
}

/// Empty text means the task is not done.
fn completed_at(r: &Row<'_>) -> rusqlite::Result<Option<String>> {
    let raw: String = r.get(14)?;
    Ok(if raw.is_empty() { None } else { Some(raw) })
}

/// Each argument follows one unit separator, so an empty list and a list of one empty argument differ.
pub(super) fn encode_args(args: &[String]) -> String {
    args.iter().flat_map(|a| ["\u{1f}", a.as_str()]).collect()
}

pub(super) fn decode_args(raw: &str) -> Vec<String> {
    raw.split('\u{1f}').skip(1).map(str::to_owned).collect()
}

pub(super) fn row_to_task(r: &Row<'_>) -> rusqlite::Result<TaskRecord> {
    let lifecycle: String = r.get(6)?;
    let runtime: String = r.get(7)?;
    let turn: String = r.get(8)?;
    let recovery: String = r.get(15)?;
    Ok(TaskRecord {
        id: parsed(r, 0, TaskId::parse)?,
        short_id: parsed(r, 1, ShortId::parse)?,
        title: r.get(2)?,
        slug: r.get(3)?,
        origin: r.get(4)?,
        cwd: r.get(5)?,
        lifecycle: Lifecycle::parse(&lifecycle).ok_or(rusqlite::Error::InvalidQuery)?,
        runtime: Runtime::parse(&runtime).ok_or(rusqlite::Error::InvalidQuery)?,
        turn: Turn::parse(&turn).ok_or(rusqlite::Error::InvalidQuery)?,
        claude_session_id: parsed(r, 9, ClaudeSessionId::parse)?,
        tmux_session: parsed(r, 10, SessionName::parse)?,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
        runtime_id: runtime_id(r)?,
        completed_at: completed_at(r)?,
        recovery: Recovery::parse(&recovery).ok_or(rusqlite::Error::InvalidQuery)?,
        claude_started: r.get::<_, i64>(16)? != 0,
        launch_args: decode_args(&r.get::<_, String>(17)?),
    })
}

/// The one insert statement. The daemon and the import both use it. `provisional` is stored in the same row.
pub(super) fn insert_row(conn: &Connection, t: &TaskRecord, provisional: bool) -> rusqlite::Result<usize> {
    let sql = format!(
        "INSERT INTO tasks ({COLUMNS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)"
    );
    conn.execute(
        &sql,
        params![
            t.id.as_str(),
            t.short_id.as_str(),
            t.title,
            t.slug,
            t.origin,
            t.cwd,
            t.lifecycle.as_str(),
            t.runtime.as_str(),
            t.turn.as_str(),
            t.claude_session_id.as_str(),
            t.tmux_session.as_str(),
            t.created_at,
            t.updated_at,
            t.runtime_id.as_ref().map_or("", RuntimeId::as_str),
            t.completed_at.as_deref().unwrap_or(""),
            t.recovery.as_str(),
            i64::from(t.claude_started),
            encode_args(&t.launch_args),
            i64::from(provisional)
        ],
    )
}
