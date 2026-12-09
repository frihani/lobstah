//! The Telegram offset table and migration 16.

use super::migrations::MIGRATIONS;
use super::*;
use std::fs;
use std::path::PathBuf;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-tmp")
        .join(format!("tg-{}-{name}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    Dir(d)
}

#[test]
fn the_offset_starts_at_zero_and_never_lowers() {
    let d = dir("never");
    let store = SqliteStore::open(&d.0.join("state.db")).unwrap();
    assert_eq!(store.telegram_offset().unwrap(), 0);
    store.set_telegram_offset(10).unwrap();
    store.set_telegram_offset(7).unwrap();
    assert_eq!(store.telegram_offset().unwrap(), 10);
    store.set_telegram_offset(11).unwrap();
    assert_eq!(store.telegram_offset().unwrap(), 11);
}

#[test]
fn the_table_holds_one_row_only() {
    let d = dir("single");
    let path = d.0.join("state.db");
    let store = SqliteStore::open(&path).unwrap();
    store.set_telegram_offset(3).unwrap();
    store.set_telegram_offset(4).unwrap();
    drop(store);
    let conn = Connection::open(&path).unwrap();
    let rows: i64 = conn.query_row("SELECT count(*) FROM channel_state", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 1);
    assert!(conn.execute("INSERT INTO channel_state (channel, next_offset) VALUES ('telegram', 1)", []).is_err());
}

#[test]
fn migration_sixteen_adds_the_table_to_a_version_fifteen_database() {
    let d = dir("migrate");
    let path = d.0.join("state.db");
    let old = MIGRATIONS[..15].join("\n");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 15;")).unwrap();
    drop(conn);
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), 23);
    assert_eq!(MIGRATIONS.len(), 23);
    store.set_telegram_offset(5).unwrap();
    assert_eq!(store.telegram_offset().unwrap(), 5);
}
