//! Every row of one task, removed in one transaction.

use lobstah_tasks::AppError;
use rusqlite::{Connection, params};

/// The Go history tables the import copied, with the column that holds the task id.
const HISTORY: [(&str, &str); 6] = [
    ("claude_sessions", "task_id"),
    ("runtimes", "task_id"),
    ("turns", "task_id"),
    ("checkpoints", "task_id"),
    ("telegram_topics", "task_id"),
    ("tasks", "id"),
];

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, AppError> {
    let found: i64 = conn
        .query_row("SELECT count(*) FROM pragma_table_info(?1) WHERE name = ?2", params![table, column], |r| r.get(0))
        .map_err(|_| AppError::Storage)?;
    Ok(found > 0)
}

/// Removes the task row, its replies, its turns and its imported history rows, or nothing.
///
/// A missing task is [`AppError::NotFound`] and the transaction rolls back.
pub(super) fn delete_task(conn: &Connection, id: &str) -> Result<(), AppError> {
    // Immediate: a deferred read-then-write transaction fails at once with BUSY when another connection holds the write lock.
    let tx = super::write_tx::write_tx(conn)?;
    for (table, column) in HISTORY {
        let name = format!("import_go_{table}");
        if has_column(&tx, &name, column)? {
            tx.execute(&format!("DELETE FROM {name} WHERE \"{column}\" = ?1"), params![id])
                .map_err(|_| AppError::Storage)?;
        }
    }
    // A prediction outlives its task: the link is cleared, the row stays.
    if has_column(&tx, "bets", "task_id")? {
        tx.execute("UPDATE bets SET task_id = NULL WHERE task_id = ?1", params![id]).map_err(|_| AppError::Storage)?;
    }
    tx.execute("DELETE FROM task_replies WHERE task_id = ?1", params![id]).map_err(|_| AppError::Storage)?;
    tx.execute("DELETE FROM turns WHERE task_id = ?1", params![id]).map_err(|_| AppError::Storage)?;
    let changed = tx.execute("DELETE FROM tasks WHERE id = ?1", params![id]).map_err(|_| AppError::Storage)?;
    if changed == 0 {
        return Err(AppError::NotFound);
    }
    tx.commit().map_err(|_| AppError::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (id TEXT PRIMARY KEY);
             CREATE TABLE task_replies (task_id TEXT, body TEXT);
             CREATE TABLE turns (task_id TEXT, prompt TEXT);
             CREATE TABLE import_go_tasks (id TEXT);
             CREATE TABLE import_go_turns (task_id TEXT, n INTEGER);
             CREATE TABLE import_go_checkpoints (other TEXT);
             CREATE TABLE import_go_daemon_state (k TEXT);
             INSERT INTO tasks VALUES ('a'), ('b');
             INSERT INTO task_replies VALUES ('a', 'x'), ('b', 'y');
             INSERT INTO turns VALUES ('a', 'p1'), ('a', 'p2'), ('b', 'p3');
             INSERT INTO import_go_tasks VALUES ('a'), ('b');
             INSERT INTO import_go_turns VALUES ('a', 1), ('a', 2), ('b', 3);
             INSERT INTO import_go_checkpoints VALUES ('a');
             INSERT INTO import_go_daemon_state VALUES ('a');",
        )
        .unwrap();
        conn
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn it_removes_every_row_of_the_task_and_no_other() {
        let conn = db();
        delete_task(&conn, "a").unwrap();
        for table in ["tasks", "task_replies", "import_go_tasks"] {
            assert_eq!(count(&conn, table), 1, "{table}");
        }
        assert_eq!(count(&conn, "import_go_turns"), 1);
        assert_eq!(count(&conn, "turns"), 1);
        let left_turn: String = conn.query_row("SELECT task_id FROM turns", [], |r| r.get(0)).unwrap();
        assert_eq!(left_turn, "b");
        let left: String = conn.query_row("SELECT id FROM tasks", [], |r| r.get(0)).unwrap();
        assert_eq!(left, "b");
    }

    #[test]
    fn a_table_without_the_column_and_the_state_table_stay_as_they_are() {
        let conn = db();
        delete_task(&conn, "a").unwrap();
        assert_eq!(count(&conn, "import_go_checkpoints"), 1);
        assert_eq!(count(&conn, "import_go_daemon_state"), 1);
    }

    #[test]
    fn a_missing_task_is_not_found_and_changes_nothing() {
        let conn = db();
        conn.execute("DELETE FROM tasks WHERE id = 'a'", []).unwrap();
        assert_eq!(delete_task(&conn, "a"), Err(AppError::NotFound));
        assert_eq!(count(&conn, "import_go_turns"), 3);
        assert_eq!(count(&conn, "task_replies"), 2);
    }

    #[test]
    fn it_waits_for_another_writer_instead_of_failing_at_once() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp/remove-busy");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db");
        let open = || {
            let c = Connection::open(&path).unwrap();
            c.busy_timeout(std::time::Duration::from_millis(5000)).unwrap();
            c
        };
        let a = open();
        a.pragma_update(None, "journal_mode", "WAL").unwrap();
        a.execute_batch("CREATE TABLE tasks (id TEXT PRIMARY KEY); CREATE TABLE task_replies (task_id TEXT, body TEXT); CREATE TABLE turns (task_id TEXT, prompt TEXT); INSERT INTO tasks VALUES ('a');").unwrap();
        let b = open();
        b.execute_batch("BEGIN IMMEDIATE").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            b.execute_batch("COMMIT").unwrap();
        });
        assert_eq!(delete_task(&a, "a"), Ok(()));
        release.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
