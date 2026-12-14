//! The `turns` table: the migration on a database with rows, the store methods and the delete.

use super::*;
use lobstah_core::ids::{ClaudeSessionId, SessionName};
use lobstah_tasks::TurnState;
use std::fs;
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let tail = format!("turns-{name}-{}", std::process::id());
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
        slug: "s".to_owned(),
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

fn dump(conn: &Connection, table: &str) -> Vec<String> {
    let sql = format!("SELECT * FROM {table} ORDER BY 1");
    let mut stmt = conn.prepare(&sql).unwrap(); // no-mut: query needs &mut Statement
    let cols = stmt.column_count();
    let rows = stmt
        .query_map([], |r| Ok((0..cols).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>().join("|")))
        .unwrap();
    rows.map(Result::unwrap).collect()
}

#[test]
fn the_turn_migration_adds_one_table_and_leaves_every_existing_row_unchanged() {
    let dir = scratch("migrate");
    let path = dir.0.join("state.db");
    let conn = Connection::open(&path).unwrap();
    let last = 10;
    let old = MIGRATIONS[..last].join("\n");
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = {last};"))
        .unwrap();
    conn.execute_batch(
        "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id, \
         tmux_session, created_at, updated_at) VALUES ('00000000-0000-4000-8000-000000000001','000001','t','sl1','o','/w','OPEN','LIVE','WORKING','00000000-0000-4000-8000-000000000011','lb-1','a','a');
         INSERT INTO task_replies (task_id, created_at, body) VALUES ('00000000-0000-4000-8000-000000000001', 'a', 'r');",
    )
    .unwrap();
    let before = (dump(&conn, "tasks"), dump(&conn, "task_replies"));
    drop(conn);
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    let conn = store.conn.lock().unwrap();
    // Entry 14 adds `stop_when_idle` (0), entry 15 `last_activity_at` (empty), entry 26 `pending_title` (NULL), entry 28 `starred_at` (NULL), at the end of each task row.
    let grown: Vec<String> = before.0.iter().map(|r| format!("{r}|Integer(0)|Text([])|Null|Null")).collect();
    assert_eq!((dump(&conn, "tasks"), dump(&conn, "task_replies")), (grown, before.1));
    assert!(dump(&conn, "turns").is_empty());
}

#[test]
fn a_turn_opens_closes_counts_and_lists_in_order() {
    let dir = scratch("flow");
    let store = SqliteStore::open(&dir.0.join("state.db")).unwrap();
    store.insert(&task(1)).unwrap();
    assert_eq!(store.close_turn(&tid(1), Some("r"), "t0"), Ok(false), "no open turn");
    store.open_turn(&tid(1), "p1", "t1").unwrap();
    assert_eq!(store.count_finished_turns(&tid(1)), Ok(0));
    store.open_turn(&tid(1), "p2", "t2").unwrap();
    assert_eq!(store.close_turn(&tid(1), Some("r2"), "t3"), Ok(true));
    store.open_turn(&tid(1), "p3", "t4").unwrap();
    assert_eq!(store.close_turn(&tid(1), None, "t5"), Ok(true));
    let got = store.turns(&tid(1)).unwrap();
    let flat: Vec<_> =
        got.iter().map(|r| (r.state, r.prompt.as_str(), r.reply.as_str(), r.ended_at.as_deref())).collect();
    assert_eq!(
        flat,
        [
            (TurnState::Interrupted, "p1", "", Some("t2")),
            (TurnState::Completed, "p2", "r2", Some("t3")),
            (TurnState::Interrupted, "p3", "", Some("t5")),
        ]
    );
    assert_eq!(store.count_finished_turns(&tid(1)), Ok(3));
    assert!(got.windows(2).all(|w| w[0].id < w[1].id));
}

#[test]
fn a_turn_for_a_missing_task_is_refused_and_delete_keeps_the_other_tasks_turns() {
    let dir = scratch("delete");
    let store = SqliteStore::open(&dir.0.join("state.db")).unwrap();
    assert_eq!(store.open_turn(&tid(9), "p", "t"), Err(AppError::Storage));
    store.insert(&task(1)).unwrap();
    store.insert(&task(2)).unwrap();
    store.open_turn(&tid(1), "a", "t").unwrap();
    store.open_turn(&tid(2), "b", "t").unwrap();
    store.delete(&tid(1)).unwrap();
    assert!(store.turns(&tid(1)).unwrap().is_empty());
    assert_eq!(store.turns(&tid(2)).unwrap().len(), 1);
}
