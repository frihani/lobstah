//! Migration 23: the `telegram_*` tables become `channel_*` and gain a `channel` column. No row is lost.

use super::migrations::MIGRATIONS;
use super::*;
use rusqlite::types::Value;
use std::fs;
use std::path::PathBuf;

pub(super) struct Dir(pub(super) PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn dir(name: &str) -> Dir {
    let d = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-tmp")
        .join(format!("chan-{}-{name}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    Dir(d)
}

const OLD_TABLES: [&str; 3] = ["telegram_topics", "telegram_outbox", "telegram_cards"];
const NEW_TABLES: [&str; 3] = ["channel_surfaces", "channel_outbox", "channel_cards"];

const ROWS: &str = "
INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id, tmux_session,
    created_at, updated_at) VALUES
  ('t1', 's1', 'one', 'one', 'cli', '/w', 'OPEN', 'LIVE', 'NEW', 'c1', 'tm1', '1', '1'),
  ('t2', 's2', 'two', 'two', 'cli', '/w', 'OPEN', 'LIVE', 'NEW', 'c2', 'tm2', '1', '1');
INSERT INTO telegram_state (id, next_offset) VALUES (1, 4242);
INSERT INTO telegram_topics (task_id, chat_id, thread_id, current_title, closed, recreate_ok_at, created_at, updated_at, icon)
  VALUES ('t1', -100, 11, 'one', 0, 0, 10, 20, 2), ('t2', -100, 12, 'two', 1, -1, 11, 21, 0);
INSERT INTO telegram_cards (id, task_id, kind, chat_id, thread_id, message_id, payload, state, created_at)
  VALUES (1, 't1', 'run', -100, 11, 777, 'ls', 'open', 30), (2, 't2', 'reopen', -100, 12, NULL, '', 'used', 31);
INSERT INTO interactions (id, task_id, session_id, kind, summary, chat_id, thread_id, created_at, expires_at)
  VALUES (1, 't1', 'c1', 'permission', 'run ls', -100, 11, 40, 90);
INSERT INTO telegram_outbox (id, task_id, chat_id, thread_id, kind, text, event_key, state, attempts, next_try_at,
    created_at, keyboard, card_id, interaction_id)
  VALUES (1, 't1', -100, 11, 'message', 'hello', 'ev-1', 'sent', 1, 0, 50, NULL, NULL, NULL),
         (2, 't1', -100, 11, 'message', 'pick', 'ev-2', 'queued', 0, 5, 51, '[[\"a\"]]', 1, 1),
         (3, NULL, -100, 12, 'farewell', 'two', NULL, 'queued', 2, 9, 52, NULL, NULL, NULL),
         (9, 't2', -100, 12, 'message', 'gone', 'ev-9', 'sent', 0, 0, 53, NULL, 2, NULL);
DELETE FROM telegram_outbox WHERE id = 9;";

pub(super) fn build_v22(path: &Path) {
    let old = MIGRATIONS[..22].join("\n");
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 22;")).unwrap();
    conn.execute_batch(ROWS).unwrap();
}

/// Builds a version 22 database and applies only migration 23.
pub(super) fn build_v23(path: &Path) {
    build_v22(path);
    let conn = open_raw(path);
    let sql = format!("BEGIN; {}\nPRAGMA user_version = 23; COMMIT;", MIGRATIONS[22]);
    conn.execute_batch(&sql).unwrap();
}

fn dump(conn: &Connection, table: &str, keep: usize) -> Vec<Vec<String>> {
    // no-mut: rusqlite statements need &mut to query
    let mut st = conn.prepare(&format!("SELECT * FROM {table} ORDER BY rowid")).unwrap();
    let n = st.column_count();
    let rows = st
        .query_map([], |r| {
            (0..n).map(|i| r.get::<_, Value>(i).map(|v| format!("{v:?}"))).collect::<Result<Vec<_>, _>>()
        })
        .unwrap();
    rows.map(|r| r.unwrap().into_iter().take(keep).collect()).collect()
}

pub(super) fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

pub(super) fn open_raw(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    conn
}

#[test]
fn migration_twenty_three_keeps_every_row_and_value() {
    let d = dir("up");
    let path = d.0.join("state.db");
    build_v22(&path);
    let before = open_raw(&path);
    let old: Vec<_> = OLD_TABLES
        .iter()
        .map(|t| (dump(&before, t, usize::MAX), before.prepare(&format!("SELECT * FROM {t}")).unwrap().column_count()))
        .collect();
    assert_eq!(old[1].0.len(), 3);
    drop(before);
    let conn = open_raw(&path);
    conn.execute_batch(&format!("BEGIN; {}\nPRAGMA user_version = 23; COMMIT;", MIGRATIONS[22])).unwrap();
    assert_eq!(count(&conn, "PRAGMA user_version"), 23);
    for (i, new) in NEW_TABLES.iter().enumerate() {
        assert_eq!(dump(&conn, new, old[i].1), old[i].0, "{new} rows");
        assert_eq!(
            count(&conn, &format!("SELECT count(*) FROM {new} WHERE channel = 'telegram'")),
            old[i].0.len() as i64
        );
    }
    let (channel, offset): (String, i64) =
        conn.query_row("SELECT channel, next_offset FROM channel_state", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((channel.as_str(), offset), ("telegram", 4242));
    assert_eq!(count(&conn, "SELECT count(*) FROM channel_state"), 1);
    assert_eq!(count(&conn, "SELECT count(*) FROM sqlite_master WHERE name LIKE 'telegram_%'"), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM sqlite_master WHERE sql LIKE '%telegram\\_%' ESCAPE '\\'"), 0);
    assert_eq!(
        count(&conn, "SELECT count(*) FROM sqlite_master WHERE name IN ('channel_outbox_task', 'channel_cards_task')"),
        2
    );
}

#[test]
fn the_outbox_sequence_continues_after_migration_twenty_three() {
    let d = dir("seq");
    let path = d.0.join("state.db");
    build_v23(&path);
    let conn = open_raw(&path);
    conn.execute(
        "INSERT INTO channel_outbox (task_id, kind, text, created_at) VALUES ('t1', 'message', 'next', 60)",
        [],
    )
    .unwrap();
    let id = conn.last_insert_rowid();
    assert_eq!(id, 10, "the deleted row 9 still counts");
    let ch: String = conn.query_row("SELECT channel FROM channel_outbox WHERE id = ?1", [id], |r| r.get(0)).unwrap();
    assert_eq!(ch, "telegram");
}

#[test]
fn foreign_keys_still_hold_after_migration_twenty_three() {
    let d = dir("fk");
    let path = d.0.join("state.db");
    build_v23(&path);
    let conn = open_raw(&path);
    assert_eq!(count(&conn, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
    let targets = |table: &str| -> Vec<String> {
        // no-mut: rusqlite statements need &mut to query
        let mut st =
            conn.prepare(&format!("SELECT \"table\" FROM pragma_foreign_key_list('{table}') ORDER BY 1")).unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(targets("channel_outbox"), ["channel_cards", "interactions", "tasks"]);
    assert_eq!(targets("channel_cards"), ["tasks"]);
    assert_eq!(targets("channel_surfaces"), ["tasks"]);
    assert_eq!(count(&conn, "SELECT count(*) FROM sqlite_master WHERE sql LIKE '%REFERENCES \"telegram%'"), 0);
    let bad = conn
        .execute("INSERT INTO channel_outbox (task_id, kind, text, created_at) VALUES ('nope', 'message', 'x', 1)", []);
    assert!(bad.is_err(), "an unknown task is refused");
    let bad = conn.execute(
        "INSERT INTO channel_outbox (task_id, kind, text, created_at, card_id) VALUES ('t1', 'message', 'x', 1, 99)",
        [],
    );
    assert!(bad.is_err(), "an unknown card is refused");
    conn.execute("DELETE FROM channel_cards WHERE id = 1", []).unwrap();
    let card: Option<i64> =
        conn.query_row("SELECT card_id FROM channel_outbox WHERE id = 2", [], |r| r.get(0)).unwrap();
    assert_eq!(card, None, "a deleted card sets the outbox card to NULL");
    conn.execute("DELETE FROM interactions WHERE id = 1", []).unwrap();
    let inter: Option<i64> =
        conn.query_row("SELECT interaction_id FROM channel_outbox WHERE id = 2", [], |r| r.get(0)).unwrap();
    assert_eq!(inter, None, "a deleted interaction sets the outbox interaction to NULL");
    conn.execute("DELETE FROM tasks WHERE id = 't1'", []).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM channel_surfaces WHERE task_id = 't1'"), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM channel_cards WHERE task_id = 't1'"), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM channel_outbox WHERE task_id = 't1'"), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM channel_outbox"), 1, "the farewell row has no task and stays");
    assert_eq!(count(&conn, "SELECT count(*) FROM channel_surfaces"), 1);
}

#[test]
fn a_fresh_database_and_an_upgraded_one_have_the_same_channel_schema() {
    let d = dir("same");
    let up = d.0.join("up.db");
    let fresh = d.0.join("fresh.db");
    build_v22(&up);
    drop(SqliteStore::open(&up).unwrap());
    drop(SqliteStore::open(&fresh).unwrap());
    let (a, b) = (open_raw(&up), open_raw(&fresh));
    let objects = "SELECT name, sql FROM sqlite_master WHERE name LIKE 'channel\\_%' ESCAPE '\\' OR tbl_name LIKE 'channel\\_%' ESCAPE '\\' ORDER BY name";
    let flat = |c: &Connection| -> Vec<(String, String)> {
        // no-mut: rusqlite statements need &mut to query
        let mut st = c.prepare(objects).unwrap();
        let rows =
            st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default())));
        rows.unwrap()
            .map(|r| r.unwrap())
            .map(|(n, s)| (n, s.split_whitespace().collect::<Vec<_>>().join(" ")))
            .collect()
    };
    let names: Vec<_> = flat(&b).into_iter().map(|(n, _)| n).collect();
    for want in ["channel_cards", "channel_outbox", "channel_outbox_task", "channel_state", "channel_surfaces"] {
        assert!(names.iter().any(|n| n == want), "{want} exists in a fresh database");
    }
    assert_eq!(flat(&a), flat(&b));
    let cols = |c: &Connection, t: &str| -> Vec<(String, String, i64, Option<String>)> {
        // no-mut: rusqlite statements need &mut to query
        let mut st =
            c.prepare(&format!("SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info('{t}')")).unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(Result::unwrap).collect()
    };
    for t in NEW_TABLES.iter().chain(["channel_state"].iter()) {
        assert_eq!(cols(&a, t), cols(&b, t), "{t} columns");
    }
}
