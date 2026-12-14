//! The `queued_inputs` and `injection_markers` tables: migration 13 on a version 12 database, FIFO, bounds,
//! constraints, markers and the cascade.

use super::*;
use lobstah_tasks::{InputStore, TaskStore};
use std::fs;
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let tail = format!("inputs-{name}-{}", std::process::id());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(tail);
    fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

const ADD_TASK: &str = "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, \
    claude_session_id, tmux_session, created_at, updated_at) VALUES ('00000000-0000-4000-8000-000000000001', \
    '000001', 't', 'sl1', 'o', '/w', 'OPEN', 'LIVE', 'WORKING', '00000000-0000-4000-8000-000000000011', 'lb-1', 'a', 'a');";

fn one(n: u8) -> String {
    ADD_TASK
        .replace("0000-4000-8000-000000000001", &format!("0000-4000-8000-0000000000{n:02}"))
        .replace("000001'", &format!("0000{n:02}'"))
        .replace("sl1", &format!("sl{n}"))
        .replace("lb-1", &format!("lb-{n}"))
}

fn open(name: &str) -> (Scratch, SqliteStore) {
    let dir = scratch(name);
    let store = SqliteStore::open(&dir.0.join("state.db")).unwrap();
    store.conn.lock().unwrap().execute_batch(&one(1)).unwrap();
    store.conn.lock().unwrap().execute_batch(&one(2)).unwrap();
    (dir, store)
}

fn t1() -> TaskId {
    TaskId::parse("00000000-0000-4000-8000-000000000001").unwrap()
}

fn t2() -> TaskId {
    TaskId::parse("00000000-0000-4000-8000-000000000002").unwrap()
}

fn rows(store: &SqliteStore, table: &str) -> i64 {
    store.conn.lock().unwrap().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[test]
fn migration_thirteen_keeps_tasks_turns_and_reminders() {
    let dir = scratch("migrate");
    let path = dir.0.join("state.db");
    let old = MIGRATIONS[..12].join("\n");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 12;")).unwrap();
    conn.execute_batch(&format!(
        "{ADD_TASK} INSERT INTO turns (task_id, state, prompt, started_at) VALUES ('00000000-0000-4000-8000-000000000001', 'IN_PROGRESS', 'p', 'a');
         INSERT INTO reminders (id, task_id, prompt, created_at, due_at) VALUES ('r1', '00000000-0000-4000-8000-000000000001', 'p', 'a', 'b');"
    ))
    .unwrap();
    drop(conn);
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), 27);
    let got = (rows(&store, "tasks"), rows(&store, "turns"), rows(&store, "reminders"));
    assert_eq!(got, (1, 1, 1));
    assert_eq!((rows(&store, "queued_inputs"), rows(&store, "injection_markers")), (0, 0));
}

#[test]
fn inputs_come_out_in_fifo_order_and_the_count_follows_the_state() {
    let (_d, store) = open("fifo");
    let ids: Vec<i64> =
        ["a", "b", "c"].iter().map(|t| store.queue_input(&t1(), t, "telegram", "n", 100).unwrap().unwrap().0).collect();
    assert!(ids[0] < ids[1] && ids[1] < ids[2]);
    store.queue_input(&t2(), "other", "desktop", "n", 100).unwrap();
    assert_eq!(store.pending_inputs(&t1()).unwrap(), 3);
    assert_eq!(store.next_input(&t1()).unwrap().unwrap().text, "a");
    assert!(store.claim_input(&t1(), ids[0], "later").unwrap());
    assert_eq!(store.next_input(&t1()).unwrap().unwrap().text, "b");
    assert_eq!((store.pending_inputs(&t1()).unwrap(), store.pending_inputs(&t2()).unwrap()), (2, 1));
}

#[test]
fn multiline_unicode_text_is_stored_as_received() {
    let (_d, store) = open("text");
    let text = "  line one\n\tline 🦞 é $(x) `y` -h;\n ";
    store.queue_input(&t1(), text, "desktop", "n", 100).unwrap();
    assert_eq!(store.next_input(&t1()).unwrap().unwrap().text, text);
}

#[test]
fn the_bound_refuses_without_a_write() {
    let (_d, store) = open("bound");
    for _ in 0..3 {
        assert!(store.queue_input(&t1(), "x", "desktop", "n", 3).unwrap().is_some());
    }
    assert_eq!(store.queue_input(&t1(), "x", "desktop", "n", 3).unwrap(), None);
    assert_eq!(rows(&store, "queued_inputs"), 3);
    assert!(store.queue_input(&t2(), "x", "desktop", "n", 3).unwrap().is_some());
}

#[test]
fn delivered_rows_are_pruned_to_the_newest_few() {
    let (_d, store) = open("prune");
    for _ in 0..25 {
        let id = store.queue_input(&t1(), "x", "desktop", "n", 100).unwrap().unwrap().0;
        assert!(store.claim_input(&t1(), id, "later").unwrap());
    }
    assert_eq!(rows(&store, "queued_inputs"), i64::try_from(lobstah_tasks::DELIVERED_KEPT).unwrap());
}

#[test]
fn the_constraints_refuse_bad_rows() {
    let (_d, store) = open("check");
    assert_eq!(store.queue_input(&t1(), "", "desktop", "n", 100), Err(AppError::Storage), "empty text");
    assert_eq!(store.queue_input(&t1(), "x", "mail", "n", 100), Err(AppError::Storage), "source");
    let big = "a".repeat(65537);
    assert_eq!(store.queue_input(&t1(), &big, "desktop", "n", 100), Err(AppError::Storage), "too long");
    assert!(store.queue_input(&t1(), &"a".repeat(65536), "desktop", "n", 100).unwrap().is_some());
    let ghost = TaskId::from_bytes([9; 16]);
    assert_eq!(store.queue_input(&ghost, "x", "desktop", "n", 100), Err(AppError::Storage), "no such task");
    assert_eq!(store.add_marker(&ghost, "x", "desktop", "n"), Err(AppError::Storage));
    assert_eq!(store.add_marker(&t1(), "", "desktop", "n"), Err(AppError::Storage));
    assert_eq!(store.add_marker(&t1(), "x", "mail", "n"), Err(AppError::Storage));
    let conn = store.conn.lock().unwrap();
    let bad_state = conn.execute(
        "INSERT INTO queued_inputs (task_id, text, source, state, created_at) VALUES (?1, 'x', 'desktop', 'DELIVERED', 'n')",
        [t1().as_str()],
    );
    assert!(bad_state.is_err(), "DELIVERED needs delivered_at");
}

#[test]
fn markers_round_trip_and_remove() {
    let (_d, store) = open("marker");
    store.add_marker(&t1(), "a\nb", "reminder", "2030-01-01T00:00:00Z").unwrap();
    store.add_marker(&t1(), "c", "telegram", "2030-01-01T00:00:01Z").unwrap();
    let got = store.markers(&t1()).unwrap();
    assert_eq!((got[0].text.as_str(), got[0].source.as_str()), ("a\nb", "reminder"));
    assert_eq!(got.len(), 2);
    store.remove_marker(got[0].id).unwrap();
    assert_eq!(store.markers(&t1()).unwrap().len(), 1);
    assert!(store.markers(&t2()).unwrap().is_empty());
}

#[test]
fn deleting_a_task_drops_its_queue_and_markers_in_one_call() {
    let (_d, store) = open("cascade");
    store.queue_input(&t1(), "x", "desktop", "n", 100).unwrap();
    store.queue_input(&t2(), "y", "desktop", "n", 100).unwrap();
    store.add_marker(&t1(), "x", "desktop", "n").unwrap();
    store.delete(&t1()).unwrap();
    assert_eq!((rows(&store, "queued_inputs"), rows(&store, "injection_markers")), (1, 0));
    assert_eq!(store.pending_inputs(&t2()).unwrap(), 1);
}

#[test]
fn a_claim_changes_a_queued_row_once_and_a_requeue_undoes_it_once() {
    let (_d, store) = open("claim");
    let id = store.queue_input(&t1(), "x", "desktop", "n", 100).unwrap().unwrap().0;
    assert!(!store.requeue_input(&t1(), id).unwrap());
    assert!(store.claim_input(&t1(), id, "later").unwrap());
    assert!(!store.claim_input(&t1(), id, "later").unwrap());
    assert_eq!(store.pending_inputs(&t1()).unwrap(), 0);
    assert!(!store.claim_input(&t2(), id, "later").unwrap());
    assert!(store.requeue_input(&t1(), id).unwrap());
    assert!(!store.requeue_input(&t1(), id).unwrap());
    assert_eq!(store.next_input(&t1()).unwrap().unwrap().id, id);
}
