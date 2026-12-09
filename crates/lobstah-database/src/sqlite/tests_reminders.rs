//! The `reminders` table: migration 12 on a version 11 database, the constraints, the store and the cascade.

use super::*;
use lobstah_core::ids::{ClaudeSessionId, SessionName};
use lobstah_tasks::{ReminderRow, ReminderStore};
use std::fs;
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let tail = format!("reminders-{name}-{}", std::process::id());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(tail);
    fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

fn tid(n: u8) -> TaskId {
    TaskId::from_bytes([n; 16])
}

fn task(n: u8) -> TaskRecord {
    let id = tid(n);
    TaskRecord {
        short_id: id.short_id(),
        tmux_session: SessionName::parse(&format!("lb-{}", id.short_id())).unwrap(),
        id,
        title: "t".to_owned(),
        slug: format!("s{n}"),
        origin: "desktop".to_owned(),
        cwd: "/w".to_owned(),
        lifecycle: Lifecycle::Open,
        runtime: Runtime::Starting,
        turn: Turn::New,
        claude_session_id: ClaudeSessionId::parse("00000000-0000-4000-8000-000000000011").unwrap(),
        created_at: "a".to_owned(),
        updated_at: "a".to_owned(),
        runtime_id: None,
        completed_at: None,
        recovery: lobstah_core::state::Recovery::None,
        claude_started: false,
        launch_args: Vec::new(),
    }
}

fn row(id: &str, task: u8, due: &str) -> ReminderRow {
    ReminderRow {
        id: id.to_owned(),
        task_id: tid(task),
        prompt: "wrapped".to_owned(),
        created_at: "2030-01-01T00:00:00Z".to_owned(),
        due_at: due.to_owned(),
        fired_at: String::new(),
        fired_via: String::new(),
        cancelled_at: String::new(),
        recur: String::new(),
        keep_open: false,
        stuck_notified_at: String::new(),
    }
}

fn open(name: &str) -> (Scratch, SqliteStore) {
    let dir = scratch(name);
    let store = SqliteStore::open(&dir.0.join("state.db")).unwrap();
    store.insert(&task(1)).unwrap();
    store.insert(&task(2)).unwrap();
    (dir, store)
}

fn count(store: &SqliteStore) -> i64 {
    store.conn.lock().unwrap().query_row("SELECT count(*) FROM reminders", [], |r| r.get(0)).unwrap()
}

#[test]
fn migration_twelve_adds_the_table_and_keeps_tasks_and_turns() {
    let dir = scratch("migrate");
    let path = dir.0.join("state.db");
    let old = MIGRATIONS[..11].join("\n");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 11;")).unwrap();
    conn.execute_batch(
        "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id, \
         tmux_session, created_at, updated_at) VALUES ('00000000-0000-4000-8000-000000000001','000001','t','sl1','o','/w','OPEN','LIVE','WORKING','00000000-0000-4000-8000-000000000011','lb-1','a','a');
         INSERT INTO turns (task_id, state, prompt, started_at) VALUES ('00000000-0000-4000-8000-000000000001', 'IN_PROGRESS', 'p', 'a');",
    )
    .unwrap();
    drop(conn);
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), 25);
    let tasks: i64 = store.conn.lock().unwrap().query_row("SELECT count(*) FROM tasks", [], |r| r.get(0)).unwrap();
    let turns: i64 = store.conn.lock().unwrap().query_row("SELECT count(*) FROM turns", [], |r| r.get(0)).unwrap();
    assert_eq!((tasks, turns, count(&store)), (1, 1, 0));
}

#[test]
fn a_reminder_round_trips() {
    let (_d, store) = open("trip");
    let mut r = row("aaaaaa11-0000-4000-8000-000000000001", 1, "2030-05-06T07:08:00Z"); // no-mut: fields are edited below
    r.recur = "daily:09:00".to_owned();
    r.keep_open = true;
    store.insert_reminder(&r).unwrap();
    assert_eq!(store.list_reminders(false).unwrap(), [r.clone()]);
    assert_eq!(store.find_reminders("aaaaaa").unwrap(), [r.clone()]);
    assert_eq!(store.find_reminders(&r.id).unwrap(), [r]);
    assert!(store.find_reminders("bbbbbb").unwrap().is_empty());
}

#[test]
fn the_constraints_refuse_bad_rows() {
    let (_d, store) = open("check");
    let bad = |edit: fn(&mut ReminderRow)| {
        let mut r = row("aaaaaa11-0000-4000-8000-000000000001", 1, "2030-05-06T07:08:00Z"); // no-mut: fields are edited below
        edit(&mut r);
        store.insert_reminder(&r)
    };
    assert_eq!(bad(|r| r.fired_at = "x".into()), Err(AppError::Storage), "fired_at without fired_via");
    assert_eq!(bad(|r| r.fired_via = "inject".into()), Err(AppError::Storage), "fired_via without fired_at");
    assert_eq!(
        bad(|r| {
            r.fired_at = "x".into();
            r.fired_via = "mail".into();
        }),
        Err(AppError::Storage)
    );
    assert_eq!(
        bad(|r| {
            r.fired_at = "x".into();
            r.fired_via = "queue".into();
            r.cancelled_at = "y".into();
        }),
        Err(AppError::Storage),
        "fired and cancelled"
    );
    assert_eq!(bad(|r| r.prompt = String::new()), Err(AppError::Storage));
    assert_eq!(bad(|r| r.due_at = String::new()), Err(AppError::Storage));
    assert_eq!(bad(|r| r.task_id = tid(9)), Err(AppError::Storage), "missing task");
    assert_eq!(count(&store), 0);
    assert_eq!(
        bad(|r| {
            r.fired_at = "x".into();
            r.fired_via = "resume_then_inject".into();
        }),
        Ok(())
    );
}

#[test]
fn list_puts_pending_first_and_hides_cancelled() {
    let (_d, store) = open("list");
    let mut fired = row("f0000000-0000-4000-8000-000000000001", 1, "2030-01-01T00:00:00Z"); // no-mut: fields are edited below
    fired.fired_at = "2030-01-01T00:00:01Z".into();
    fired.fired_via = "inject".into();
    store.insert_reminder(&row("b0000000-0000-4000-8000-000000000001", 1, "2030-03-01T00:00:00Z")).unwrap();
    store.insert_reminder(&fired).unwrap();
    store.insert_reminder(&row("c0000000-0000-4000-8000-000000000001", 2, "2030-01-01T00:00:00Z")).unwrap();
    store.insert_reminder(&row("a0000000-0000-4000-8000-000000000001", 2, "2030-02-01T00:00:00Z")).unwrap();
    assert_eq!(store.cancel_reminder("c0000000-0000-4000-8000-000000000001", "now"), Ok(true));
    let first = |all| store.list_reminders(all).unwrap().iter().map(|r| r.id[..1].to_owned()).collect::<Vec<_>>();
    assert_eq!(first(false), ["a", "b"]);
    assert_eq!(first(true), ["a", "b", "f"]);
    assert_eq!(count(&store), 4, "a cancelled row stays stored");
}

#[test]
fn cancel_changes_only_a_pending_row() {
    let (_d, store) = open("cancel");
    let mut fired = row("f0000000-0000-4000-8000-000000000001", 1, "2030-01-01T00:00:00Z"); // no-mut: fields are edited below
    fired.fired_at = "t".into();
    fired.fired_via = "queue".into();
    store.insert_reminder(&fired).unwrap();
    store.insert_reminder(&row("a0000000-0000-4000-8000-000000000001", 1, "2030-01-01T00:00:00Z")).unwrap();
    assert_eq!(store.cancel_reminder(&fired.id, "n"), Ok(false));
    assert_eq!(store.cancel_reminder("a0000000-0000-4000-8000-000000000001", "n"), Ok(true));
    assert_eq!(store.cancel_reminder("a0000000-0000-4000-8000-000000000001", "n"), Ok(false));
    assert_eq!(store.cancel_reminder("zzzz", "n"), Ok(false));
}

#[test]
fn a_task_delete_takes_its_reminders_and_no_others() {
    let (_d, store) = open("cascade");
    store.insert_reminder(&row("a0000000-0000-4000-8000-000000000001", 1, "2030-01-01T00:00:00Z")).unwrap();
    store.insert_reminder(&row("b0000000-0000-4000-8000-000000000001", 2, "2030-01-01T00:00:00Z")).unwrap();
    store.delete(&tid(1)).unwrap();
    let left = store.list_reminders(true).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].task_id, tid(2));
}

#[test]
fn the_schema_is_strict_with_a_cascading_key() {
    let (_d, store) = open("schema");
    let sql: String = store
        .conn
        .lock()
        .unwrap()
        .query_row("SELECT sql FROM sqlite_master WHERE name = 'reminders'", [], |r| r.get(0))
        .unwrap();
    assert!(sql.contains("STRICT") && sql.contains("ON DELETE CASCADE"), "{sql}");
}

#[test]
fn mark_stuck_sets_the_column_once_and_ignores_an_unknown_id() {
    let (_d, store) = open("mark-stuck");
    let r = row("a0000000-0000-4000-8000-000000000001", 1, "2030-01-01T00:00:00Z");
    store.insert_reminder(&r).unwrap();
    assert!(store.reminder_mark_stuck(&r.id, "first").unwrap());
    assert!(!store.reminder_mark_stuck(&r.id, "second").unwrap());
    assert_eq!(store.find_reminders(&r.id).unwrap()[0].stuck_notified_at, "first");
    assert!(!store.reminder_mark_stuck("a0000000-0000-4000-8000-0000000000ff", "x").unwrap());
}

#[test]
fn a_finished_topic_with_a_pending_topic_row_is_not_listed_again() {
    let (_d, store) = open("sweep-pending");
    let id = tid(1).as_str().to_owned();
    let topic =
        TopicRow { chat_id: 22, thread_id: 7, title: "t".to_owned(), closed: false, created_at: 1, recreate_ok_at: 0 };
    store.telegram_save_topic(&id, &topic, 1).unwrap();
    store
        .conn
        .lock()
        .unwrap()
        .execute("UPDATE tasks SET lifecycle = 'DONE', completed_at = 'a' WHERE id = ?1", [&id])
        .unwrap();
    assert_eq!(store.finished_open_topics().unwrap().len(), 1);
    let chunks = [lobstah_core::telegram::Outgoing::new("t")];
    store.telegram_enqueue(&id, "topic_archived", &chunks, None, false, 2).unwrap();
    assert!(store.finished_open_topics().unwrap().is_empty());
    let row = store.telegram_heads_due(10).unwrap().remove(0);
    store.telegram_mark_sent(row.id).unwrap();
    assert_eq!(store.finished_open_topics().unwrap().len(), 1);
    store.telegram_set_closed(&id, true, 3).unwrap();
    assert!(store.finished_open_topics().unwrap().is_empty());
}
