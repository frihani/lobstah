//! The one way to open a write transaction on the state database.

use lobstah_tasks::AppError;
use rusqlite::{Connection, Transaction, TransactionBehavior};

/// Starts a write transaction that takes the write lock at once.
///
/// A deferred transaction that reads and then writes gets BUSY at once when another connection wrote in
/// between. The busy timeout does not cover that upgrade. An immediate one waits for the lock instead.
pub(super) fn write_tx(conn: &Connection) -> Result<Transaction<'_>, AppError> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(|_| AppError::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn open(path: &std::path::Path) -> Connection {
        let c = Connection::open(path).unwrap();
        c.busy_timeout(Duration::from_millis(5000)).unwrap();
        c
    }

    fn two_connections(name: &str) -> (std::path::PathBuf, Connection, Connection) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = open(&dir.join("db"));
        a.pragma_update(None, "journal_mode", "WAL").unwrap();
        a.execute_batch("CREATE TABLE t (n INTEGER); INSERT INTO t VALUES (1);").unwrap();
        let b = open(&dir.join("db"));
        (dir, a, b)
    }

    fn hold_for_300_ms(b: Connection, write: &'static str) -> std::thread::JoinHandle<()> {
        b.execute_batch("BEGIN IMMEDIATE").unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            b.execute_batch(write).unwrap();
            b.execute_batch("COMMIT").unwrap();
        })
    }

    #[test]
    fn it_waits_for_another_writer_and_keeps_its_write() {
        let (dir, a, b) = two_connections("write-tx-wait");
        let release = hold_for_300_ms(b, "INSERT INTO t VALUES (2)");
        let tx = write_tx(&a).unwrap();
        tx.execute("INSERT INTO t VALUES (3)", []).unwrap();
        tx.commit().unwrap();
        release.join().unwrap();
        let sum: i64 = a.query_row("SELECT sum(n) FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(sum, 6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_read_then_write_call_site_succeeds_when_another_writer_wrote_in_between() {
        let (dir, a, b) = two_connections("write-tx-site");
        let release = hold_for_300_ms(b, "INSERT INTO t VALUES (2)");
        // The same shape as the store sites: the first statement is a read, the second a write.
        let tx = write_tx(&a).unwrap();
        let seen: i64 = tx.query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(seen, 2);
        tx.execute("INSERT INTO t VALUES (?1)", [seen]).unwrap();
        assert_eq!(tx.commit(), Ok(()));
        release.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
