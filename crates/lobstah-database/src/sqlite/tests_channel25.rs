//! Migration 25: interaction ids as text, the `cleared` column, the `slack` source, `channel_seen`.

use super::migrations::MIGRATIONS;
use super::tests_channel::{build_v22, count, dir, open_raw};
use super::tests_channel_port::{ch, tg};
use super::tests_channel24::{migrate_to_24, rows, text};
use super::tests_interactions::{ended_card, open};
use super::*;
use lobstah_core::channel::ids::MessageId;
use lobstah_tasks::{ChannelInteractionEnds, ChannelInteractions, ChannelState};

const NULL: &str = "Null";
const EXTRA: &str = "
INSERT INTO interactions (id, task_id, session_id, kind, summary, state, answer, resolved_by, chat_id, thread_id,
    message_id, created_at, expires_at, resolved_at, choice, payload) VALUES
  (2, 't1', 'c1', 'permission', 'p', 'pending', NULL, NULL, -100, 11, 500, 41, 91, NULL, NULL, NULL),
  (3, 't1', 'c1', 'permission', 'e', 'expired', NULL, NULL, -100, 11, -501, 42, 92, 100, NULL, NULL),
  (4, 't2', 'c2', 'question', 'c', 'cancelled', NULL, NULL, -100, 12, NULL, 43, 93, 101, NULL, '[\"a\"]'),
  (5, 't2', 'c2', 'question', 'r', 'resolved', NULL, 'telegram', -100, 12, 502, 44, 94, 102, 2, '[\"a\",\"b\"]'),
  (6, 't1', 'c1', 'plan', 'z', 'resolved', 'deny', 'desktop', 0, 0, NULL, 45, 95, 103, NULL, NULL),
  (7, 't1', 'c1', 'permission', 'big', 'pending', NULL, NULL, -1001234567890, 7, 9007199254740993, 46, 96, NULL, NULL, NULL),
  (9, 't1', 'c1', 'permission', 'gone', 'cancelled', NULL, NULL, 0, 0, NULL, 47, 97, 104, NULL, NULL);
DELETE FROM interactions WHERE id = 9;
INSERT INTO telegram_outbox (id, task_id, chat_id, thread_id, kind, text, event_key, state, attempts, next_try_at,
    created_at, interaction_id) VALUES
  (4, 't1', -100, 11, 'message', 'cleared', 'permission:3', 'sent', 1, 0, 60, 3),
  (5, 't2', -100, 12, 'message', 'chosen', 'permission:5', 'queued', 0, 0, 61, 5);
INSERT INTO queued_inputs (id, task_id, text, source, state, created_at, delivered_at) VALUES
  (1, 't1', 'a', 'desktop', 'QUEUED', 'x', ''), (2, 't1', 'b', 'telegram', 'DELIVERED', 'x', 'y'),
  (3, 't1', 'c', 'reminder', 'QUEUED', 'x', ''), (4, 't1', 'd', 'recovery', 'QUEUED', 'x', ''),
  (8, 't1', 'e', 'desktop', 'QUEUED', 'x', '');
DELETE FROM queued_inputs WHERE id = 8;
INSERT INTO injection_markers (id, task_id, prompt_text, source, created_at) VALUES
  (1, 't1', 'a', 'desktop', 'x'), (2, 't1', 'b', 'telegram', 'x'), (3, 't1', 'c', 'reminder', 'x'),
  (4, 't1', 'd', 'recovery', 'x'), (6, 't1', 'e', 'desktop', 'x');
DELETE FROM injection_markers WHERE id = 6;";

const SAME: &str = "SELECT id, task_id, session_id, kind, summary, state, answer, resolved_by, created_at, expires_at,
    resolved_at, choice, payload FROM interactions ORDER BY id";
const SEQ: &str = "SELECT name, seq FROM sqlite_sequence
    WHERE name IN ('interactions', 'channel_outbox', 'queued_inputs', 'injection_markers') ORDER BY name";

fn migrate_to_25(path: &Path) {
    let conn = open_raw(path);
    conn.execute_batch(&format!("BEGIN; {}\nPRAGMA user_version = 25; COMMIT;", MIGRATIONS[24])).unwrap();
}

fn v24_with_extras(path: &Path) {
    build_v22(path);
    let conn = open_raw(path);
    conn.execute_batch(EXTRA).unwrap();
    conn.execute_batch(&format!("BEGIN; {}\nPRAGMA user_version = 23; COMMIT;", MIGRATIONS[22])).unwrap();
    drop(conn);
    migrate_to_24(path);
}

fn refs_of(id: &str) -> Vec<String> {
    let t = |s: &str| text(s);
    match id {
        "1" => vec![t("-100"), t("11"), NULL.into(), "Integer(0)".into()],
        "2" => vec![t("-100"), t("11"), t("500"), "Integer(0)".into()],
        "3" => vec![t("-100"), t("11"), t("501"), "Integer(1)".into()],
        "4" => vec![t("-100"), t("12"), NULL.into(), "Integer(0)".into()],
        "5" => vec![t("-100"), t("12"), t("502"), "Integer(0)".into()],
        "6" => vec![t(""), t(""), NULL.into(), "Integer(0)".into()],
        _ => vec![t("-1001234567890"), t("7"), t("9007199254740993"), "Integer(0)".into()],
    }
}

#[test]
fn migration_twenty_five_keeps_every_row_link_id_and_sequence() {
    let d = dir("m25");
    let path = d.0.join("state.db");
    v24_with_extras(&path);
    let conn = open_raw(&path);
    let old_same = rows(&conn, SAME);
    assert_eq!(old_same.len(), 7);
    let old_outbox = rows(&conn, "SELECT * FROM channel_outbox ORDER BY id");
    let old_inputs = rows(&conn, "SELECT * FROM queued_inputs ORDER BY id");
    let old_marks = rows(&conn, "SELECT * FROM injection_markers ORDER BY id");
    let old_seq = rows(&conn, SEQ);
    assert_eq!(old_seq.len(), 4);
    drop(conn);
    migrate_to_25(&path);
    let conn = open_raw(&path);
    assert_eq!(count(&conn, "PRAGMA user_version"), 25);
    assert_eq!(rows(&conn, SAME), old_same);
    for row in rows(&conn, "SELECT id, area_ref, thread_ref, message_ref, cleared FROM interactions ORDER BY id") {
        let id = row[0].trim_start_matches("Integer(").trim_end_matches(')').to_owned();
        assert_eq!(row[1..], refs_of(&id), "interaction {id}");
    }
    assert_eq!(count(&conn, "SELECT count(*) FROM interactions WHERE channel = 'telegram'"), 7);
    assert_eq!(rows(&conn, "SELECT * FROM channel_outbox ORDER BY id"), old_outbox);
    assert_eq!(rows(&conn, "SELECT * FROM queued_inputs ORDER BY id"), old_inputs);
    assert_eq!(rows(&conn, "SELECT * FROM injection_markers ORDER BY id"), old_marks);
    assert_eq!(rows(&conn, SEQ), old_seq);
    let links =
        rows(&conn, "SELECT id, interaction_id FROM channel_outbox WHERE interaction_id IS NOT NULL ORDER BY id");
    assert_eq!(links, [["Integer(2)", "Integer(1)"], ["Integer(4)", "Integer(3)"], ["Integer(5)", "Integer(5)"]]);
    assert_eq!(count(&conn, "SELECT count(*) FROM pragma_foreign_key_check"), 0);
    let targets = |table: &str| -> Vec<String> {
        // no-mut: rusqlite statements need &mut to query
        let mut st =
            conn.prepare(&format!("SELECT \"table\" FROM pragma_foreign_key_list('{table}') ORDER BY 1")).unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(targets("channel_outbox"), ["channel_cards", "interactions", "tasks"]);
    for t in ["interactions", "queued_inputs", "injection_markers"] {
        assert_eq!(targets(t), ["tasks"], "{t}");
    }
    let left = "SELECT count(*) FROM sqlite_master WHERE name LIKE '%\\_n' ESCAPE '\\' OR name LIKE '%hold' OR name LIKE 'telegram\\_%' ESCAPE '\\'";
    assert_eq!(count(&conn, left), 0);
    let idx = "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name IN ('interactions_task',
        'queued_inputs_task', 'injection_markers_task', 'channel_outbox_task')";
    assert_eq!(count(&conn, idx), 4);
    for (table, cols) in
        [("queued_inputs", "task_id, text, source"), ("injection_markers", "task_id, prompt_text, source")]
    {
        let ins = |v: &str| {
            conn.execute(&format!("INSERT INTO {table} ({cols}, created_at) VALUES ('t1', 'z', '{v}', 'x')"), [])
        };
        ins("slack").unwrap();
        assert!(ins("matrix").is_err(), "{table} refuses an unknown source");
    }
    let by = |by: &str, ch: &str| {
        conn.execute(
            "INSERT INTO interactions (task_id, session_id, kind, summary, state, resolved_by, channel, created_at, expires_at)
             VALUES ('t1', 's', 'permission', 'x', 'resolved', ?1, ?2, 1, 2)",
            [by, ch],
        )
    };
    by("slack", "slack").unwrap();
    by("desktop", "slack").unwrap();
    assert!(by("slack", "telegram").is_err(), "a channel resolves only its own rows");
    assert_eq!(count(&conn, "SELECT max(id) FROM interactions"), 11);
}

#[test]
fn the_cleared_mark_is_exactly_once_and_reads_as_the_old_negative_id() {
    let (_s, store, task) = open("m25mark");
    let a = ended_card(&store, &task, 1, 1000);
    let b = ended_card(&store, &task, 2, 100_000);
    let first = store.interaction_take_ended(&tg(), 2000).unwrap();
    assert_eq!(first.iter().map(|r| r.id).collect::<Vec<_>>(), [a]);
    assert_eq!((first[0].message.clone(), first[0].cleared), (Some(MessageId::from_number(901)), false));
    assert!(store.interaction_take_ended(&tg(), 2001).unwrap().is_empty());
    assert_eq!(store.interaction_cancel_all(&tg(), 2002).unwrap(), 1);
    assert!(store.interaction_take_ended(&tg(), 2003).unwrap().is_empty());
    let cleared = store.interaction(&tg(), a).unwrap().unwrap();
    assert_eq!(
        (cleared.message, cleared.cleared),
        (Some(MessageId::from_number(901)), true),
        "a cleared card is marked"
    );
    assert_eq!(store.interaction(&tg(), b).unwrap().unwrap().message, None, "cancel-all leaves no message");
    assert!(!store.interaction_resolve(a, "allow", "telegram", 2002).unwrap(), "a cleared row cannot be answered");
    let raw = open_raw(&_s.0.join("state.db"));
    assert_eq!(count(&raw, &format!("SELECT cleared FROM interactions WHERE id = {a}")), 1);
    assert_eq!(count(&raw, &format!("SELECT count(*) FROM interactions WHERE id = {b} AND cleared = 0")), 1);
}

#[test]
fn channel_seen_inserts_once_and_prunes_old_keys() {
    let (_s, store, _task) = open("m25seen");
    assert!(store.seen_insert(&ch("slack"), "k1", 100).unwrap());
    assert!(!store.seen_insert(&ch("slack"), "k1", 200).unwrap());
    assert!(store.seen_insert(&ch("telegram"), "k1", 300).unwrap());
    assert_eq!(store.seen_prune(300).unwrap(), 1);
    assert_eq!(store.seen_prune(300).unwrap(), 0);
    assert!(!store.seen_insert(&ch("telegram"), "k1", 400).unwrap());
    assert!(store.seen_insert(&ch("slack"), "k1", 400).unwrap());
}

#[test]
fn a_fresh_database_and_an_upgraded_one_have_the_same_columns_and_indexes() {
    let d = dir("m25same");
    let (up, fresh) = (d.0.join("up.db"), d.0.join("fresh.db"));
    v24_with_extras(&up);
    migrate_to_25(&up);
    drop(SqliteStore::open(&fresh).unwrap());
    let (a, b) = (open_raw(&up), open_raw(&fresh));
    for t in ["interactions", "queued_inputs", "injection_markers", "channel_seen", "channel_outbox"] {
        let cols = format!("SELECT cid, name, type, \"notnull\", dflt_value, pk FROM pragma_table_info('{t}')");
        let idx = format!("SELECT name, \"unique\", origin, partial FROM pragma_index_list('{t}') ORDER BY name");
        assert_eq!(rows(&a, &cols), rows(&b, &cols), "{t} columns");
        assert_eq!(rows(&a, &idx), rows(&b, &idx), "{t} indexes");
    }
}

#[test]
fn a_card_cleared_before_the_upgrade_is_not_taken_again_through_the_store() {
    let d = dir("m25taken");
    let path = d.0.join("state.db");
    v24_with_extras(&path);
    migrate_to_25(&path);
    let store = SqliteStore::open(&path).unwrap();
    let old = store.interaction(&tg(), 3).unwrap().unwrap();
    assert_eq!((old.message, old.cleared), (Some(MessageId::from_number(501)), true), "the old mark is kept");
    let live = store.interaction(&tg(), 2).unwrap().unwrap();
    assert_eq!((live.message, live.cleared), (Some(MessageId::from_number(500)), false));
    let taken = store.interaction_take_ended(&tg(), 1000).unwrap();
    assert!(taken.iter().all(|r| r.id != 3), "a cleared card is taken again");
    assert!(store.interaction_take_ended(&tg(), 1001).unwrap().iter().all(|r| r.id != 3));
}
