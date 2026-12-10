//! Migration 24: channel ids become text, uniqueness gets the channel. No row, link or sequence position is lost.

use super::migrations::MIGRATIONS;
use super::tests_channel::{build_v22, build_v23, count, dir, open_raw};
use super::tests_channel_port::{at, offset, set_offset, tg, to};
use super::*;
use lobstah_tasks::{ChannelOutbox, ChannelSurfaces, SurfaceRow};
use rusqlite::types::Value;

const BIG: i64 = -1_001_234_567_890;
const EXTRA: &str = "
INSERT INTO telegram_cards (id, task_id, kind, chat_id, thread_id, message_id, payload, state, created_at)
  VALUES (3, 't1', 'run', -1001234567890, 7, 9007199254740993, 'pwd', 'open', 32);
INSERT INTO telegram_outbox (id, task_id, chat_id, thread_id, kind, text, event_key, state, attempts, next_try_at,
    created_at)
  VALUES (4, NULL, 0, 0, 'farewell', 'bye', NULL, 'queued', 0, 0, 54),
         (5, 't1', -1001234567890, 7, 'message', 'big', 'ev-5', 'queued', 0, 0, 55);";

pub(super) fn rows(conn: &Connection, sql: &str) -> Vec<Vec<String>> {
    // no-mut: rusqlite statements need &mut to query
    let mut st = conn.prepare(sql).unwrap();
    let n = st.column_count();
    let it = st
        .query_map([], |r| {
            (0..n).map(|i| r.get::<_, Value>(i).map(|v| format!("{v:?}"))).collect::<Result<Vec<_>, _>>()
        })
        .unwrap();
    it.map(Result::unwrap).collect()
}

fn v22_with_extras(path: &Path) {
    build_v22(path);
    open_raw(path).execute_batch(EXTRA).unwrap();
}

pub(super) fn migrate_to_24(path: &Path) {
    let conn = open_raw(path);
    conn.execute_batch(&format!("BEGIN; {}\nPRAGMA user_version = 24; COMMIT;", MIGRATIONS[23])).unwrap();
}

const OLD_SURFACES: &str =
    "SELECT task_id, channel, CAST(chat_id AS TEXT), CAST(thread_id AS TEXT), current_title, closed,
    recreate_ok_at, icon, created_at, updated_at FROM channel_surfaces ORDER BY task_id";
const NEW_SURFACES: &str = "SELECT task_id, channel, area_ref, thread_ref, current_title, closed, recreate_ok_at, icon,
    created_at, updated_at FROM channel_surfaces ORDER BY task_id";
const OLD_OUTBOX: &str = "SELECT id, task_id, channel, CASE WHEN chat_id = 0 THEN '' ELSE CAST(chat_id AS TEXT) END,
    CASE WHEN thread_id = 0 THEN '' ELSE CAST(thread_id AS TEXT) END, step, group_id, kind, text, event_key, alert, state,
    attempts, next_try_at, created_at, keyboard, card_id, interaction_id FROM channel_outbox ORDER BY id";
const NEW_OUTBOX: &str =
    "SELECT id, task_id, channel, area_ref, thread_ref, step, group_id, kind, text, event_key, alert,
    state, attempts, next_try_at, created_at, keyboard, card_id, interaction_id FROM channel_outbox ORDER BY id";
const OLD_CARDS: &str = "SELECT id, task_id, kind, channel, CAST(chat_id AS TEXT), CAST(thread_id AS TEXT),
    CAST(message_id AS TEXT), payload, state, created_at FROM channel_cards ORDER BY id";
const NEW_CARDS: &str =
    "SELECT id, task_id, kind, channel, area_ref, thread_ref, message_ref, payload, state, created_at
    FROM channel_cards ORDER BY id";

pub(super) fn text(s: &str) -> String {
    format!("Text({s:?})")
}

#[test]
fn migration_twenty_four_keeps_every_row_column_link_and_sequence() {
    let d = dir("m24");
    let path = d.0.join("state.db");
    v22_with_extras(&path);
    let seq_before = count(&open_raw(&path), "SELECT seq FROM sqlite_sequence WHERE name = 'telegram_outbox'");
    assert_eq!(seq_before, 9);
    let conn = open_raw(&path);
    conn.execute_batch(&format!("BEGIN; {}\nPRAGMA user_version = 23; COMMIT;", MIGRATIONS[22])).unwrap();
    let old = [OLD_SURFACES, OLD_OUTBOX, OLD_CARDS].map(|q| rows(&conn, q));
    assert_eq!((old[0].len(), old[1].len(), old[2].len()), (2, 5, 3));
    drop(conn);
    migrate_to_24(&path);
    let conn = open_raw(&path);
    assert_eq!(rows(&conn, NEW_SURFACES), old[0]);
    assert_eq!(rows(&conn, NEW_OUTBOX), old[1]);
    assert_eq!(rows(&conn, NEW_CARDS), old[2]);
    let area = |sql: &str| rows(&conn, sql);
    assert_eq!(
        area("SELECT area_ref, thread_ref FROM channel_outbox WHERE id = 5"),
        [[text("-1001234567890"), text("7")]]
    );
    assert_eq!(area("SELECT area_ref, thread_ref FROM channel_outbox WHERE id = 4"), [[text(""), text("")]]);
    assert_eq!(
        area("SELECT message_ref FROM channel_cards ORDER BY id"),
        [[text("777")], ["Null".into()], [text("9007199254740993")]]
    );
    assert_eq!(area("SELECT cursor FROM channel_state"), [[text("4242")]]);
    assert_eq!(
        area("SELECT task_id, header_ref, closed, recreate_ok_at, icon FROM channel_surfaces ORDER BY task_id")[1][1..],
        [text(""), "Integer(1)".into(), "Integer(-1)".into(), "Integer(0)".into()]
    );
    assert_eq!(area("SELECT card_id, interaction_id FROM channel_outbox WHERE id = 2"), [["Integer(1)", "Integer(1)"]]);
    assert_eq!(count(&conn, "SELECT count(*) FROM channel_outbox WHERE task_id IS NULL"), 2);
    assert_eq!(count(&conn, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM sqlite_master WHERE name LIKE '%\\_n' ESCAPE '\\' OR name LIKE '%\\_hold' ESCAPE '\\' OR name LIKE 'telegram\\_%' ESCAPE '\\'"
        ),
        0
    );
    assert_eq!(
        count(&conn, "SELECT count(*) FROM sqlite_master WHERE name IN ('channel_outbox_task', 'channel_cards_task')"),
        2
    );
    let targets = |table: &str| -> Vec<String> {
        // no-mut: rusqlite statements need &mut to query
        let mut st =
            conn.prepare(&format!("SELECT \"table\" FROM pragma_foreign_key_list('{table}') ORDER BY 1")).unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(targets("channel_outbox"), ["channel_cards", "interactions", "tasks"]);
    assert_eq!(targets("channel_cards"), ["tasks"]);
    assert_eq!(targets("channel_surfaces"), ["tasks"]);
    conn.execute(
        "INSERT INTO channel_outbox (task_id, kind, text, created_at) VALUES ('t1', 'message', 'next', 60)",
        [],
    )
    .unwrap();
    assert_eq!(conn.last_insert_rowid(), 10, "the sequence continues above the old maximum");
    let dup = "INSERT INTO channel_outbox (task_id, kind, text, event_key, created_at, channel) VALUES ('t1', 'message', 'x', 'ev-1', 1, ?1)";
    assert!(conn.execute(dup, ["telegram"]).is_err(), "same channel and key is refused");
    conn.execute(dup, ["slack"]).unwrap();
    let surf =
        "INSERT INTO channel_surfaces (task_id, channel, area_ref, thread_ref, current_title, created_at, updated_at)
        VALUES ('t1', ?1, '-100', '11', 'x', 1, 1)";
    assert!(conn.execute(surf, ["telegram"]).is_err(), "one surface per task and channel");
    conn.execute(surf, ["slack"]).unwrap();
    conn.execute(
        "INSERT INTO channel_surfaces (task_id, channel, area_ref, thread_ref, current_title, created_at, updated_at)
        VALUES ('t2', 'slack', '-100', '11', 'x', 1, 1)",
        [],
    )
    .unwrap();
    conn.execute("DELETE FROM channel_cards WHERE id = 1", []).unwrap();
    assert_eq!(
        area("SELECT card_id FROM channel_outbox WHERE id = 2"),
        [["Null".to_owned()]],
        "a deleted card still nulls the link"
    );
}

#[test]
fn a_fresh_database_and_an_upgraded_one_have_the_same_channel_columns_and_indexes() {
    let d = dir("m24same");
    let (up, fresh) = (d.0.join("up.db"), d.0.join("fresh.db"));
    build_v23(&up);
    migrate_to_24(&up);
    drop(SqliteStore::open(&fresh).unwrap());
    let (a, b) = (open_raw(&up), open_raw(&fresh));
    for t in ["channel_surfaces", "channel_outbox", "channel_cards", "channel_state"] {
        let cols = format!("SELECT cid, name, type, \"notnull\", dflt_value, pk FROM pragma_table_info('{t}')");
        let idx = format!("SELECT name, \"unique\", origin, partial FROM pragma_index_list('{t}') ORDER BY name");
        assert_eq!(rows(&a, &cols), rows(&b, &cols), "{t} columns");
        assert_eq!(rows(&a, &idx), rows(&b, &idx), "{t} indexes");
    }
}

#[test]
fn ids_round_trip_through_the_store_and_the_offset_keeps_the_larger_value() {
    let d = dir("m24rt");
    let store = SqliteStore::open(&d.0.join("state.db")).unwrap();
    for (w, want) in [(100, 100), (99, 100)] {
        set_offset(&store, w);
        assert_eq!(offset(&store), want);
    }
    let fresh = SqliteStore::open(&d.0.join("two.db")).unwrap();
    set_offset(&fresh, 9);
    set_offset(&fresh, 10);
    assert_eq!(offset(&fresh), 10);
    assert_eq!(store.task_of_thread(&at(BIG, 7)).unwrap(), None);
    let raw = open_raw(&d.0.join("state.db"));
    raw.execute_batch(
        "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id,
         tmux_session, created_at, updated_at) VALUES ('t1', 's1', 'one', 'one', 'cli', '/w', 'OPEN', 'LIVE', 'NEW',
         'c1', 'tm1', '1', '1');",
    )
    .unwrap();
    let topic = SurfaceRow {
        surface: at(BIG, 9_007_199_254_740_993),
        title: "one".to_owned(),
        closed: false,
        created_at: 5,
        recreate_ok_at: -1,
    };
    store.save_surface("t1", &topic, 6).unwrap();
    let back = store.surface(&tg(), "t1").unwrap().unwrap();
    assert_eq!((back.surface, back.recreate_ok_at), (at(BIG, 9_007_199_254_740_993), -1));
    assert_eq!(store.task_of_thread(&at(BIG, 9_007_199_254_740_993)).unwrap().as_deref(), Some("t1"));
    assert_eq!(store.surface_thread(&tg(), "t1").unwrap(), Some(at(BIG, 9_007_199_254_740_993)));
    store.outbox_enqueue_direct(&to(BIG, 0), &lobstah_core::channel::Outgoing::new("hi"), 1).unwrap();
    let conn = open_raw(&d.0.join("state.db"));
    assert_eq!(rows(&conn, "SELECT area_ref, thread_ref FROM channel_outbox"), [[text("-1001234567890"), text("")]]);
}

#[test]
fn an_emptied_outbox_keeps_its_sequence_through_the_upgrade() {
    let d = dir("m24empty");
    let path = d.0.join("state.db");
    build_v22(&path);
    let conn = open_raw(&path);
    assert_eq!(count(&conn, "SELECT seq FROM sqlite_sequence WHERE name = 'telegram_outbox'"), 9);
    conn.execute("DELETE FROM telegram_outbox", []).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM telegram_outbox"), 0);
    assert_eq!(count(&conn, "SELECT seq FROM sqlite_sequence WHERE name = 'telegram_outbox'"), 9);
    conn.execute_batch(&format!("BEGIN; {}\nPRAGMA user_version = 23; COMMIT;", MIGRATIONS[22])).unwrap();
    drop(conn);
    migrate_to_24(&path);
    let conn = open_raw(&path);
    assert_eq!(count(&conn, "SELECT count(*) FROM channel_outbox"), 0);
    assert_eq!(count(&conn, "SELECT seq FROM sqlite_sequence WHERE name = 'channel_outbox'"), 9);
    conn.execute(
        "INSERT INTO channel_outbox (task_id, kind, text, created_at) VALUES ('t1', 'message', 'next', 60)",
        [],
    )
    .unwrap();
    assert_eq!(conn.last_insert_rowid(), 10);
}

#[test]
fn an_old_farewell_row_still_blocks_a_second_farewell_after_the_upgrade() {
    let d = dir("m24farewell");
    let path = d.0.join("state.db");
    build_v22(&path);
    let conn = open_raw(&path);
    conn.execute_batch(
        "INSERT INTO telegram_outbox (task_id, chat_id, thread_id, kind, text, event_key, state, attempts, next_try_at,
            created_at) VALUES (NULL, -100, 11, 'farewell', 'bye', 'farewell:-100:11', 'queued', 0, 0, 70);",
    )
    .unwrap();
    conn.execute_batch(&format!("BEGIN; {}\nPRAGMA user_version = 23; COMMIT;", MIGRATIONS[22])).unwrap();
    drop(conn);
    migrate_to_24(&path);
    let before = count(&open_raw(&path), "SELECT count(*) FROM channel_outbox");
    let store = SqliteStore::open(&path).unwrap();
    let queued = store.outbox_queue_farewell(&tg(), "t1", &lobstah_core::channel::Outgoing::new("bye"), 99).unwrap();
    assert!(!queued, "the old farewell key still dedups");
    assert_eq!(count(&open_raw(&path), "SELECT count(*) FROM channel_outbox"), before);
}
