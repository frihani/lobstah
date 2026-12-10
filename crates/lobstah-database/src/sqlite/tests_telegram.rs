//! The Telegram offset table and migration 16.

use super::migrations::MIGRATIONS;
use super::tests_channel_port::{offset, set_offset};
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
    assert_eq!(offset(&store), 0);
    set_offset(&store, 10);
    set_offset(&store, 7);
    assert_eq!(offset(&store), 10);
    set_offset(&store, 11);
    assert_eq!(offset(&store), 11);
}

#[test]
fn the_table_holds_one_row_only() {
    let d = dir("single");
    let path = d.0.join("state.db");
    let store = SqliteStore::open(&path).unwrap();
    set_offset(&store, 3);
    set_offset(&store, 4);
    drop(store);
    let conn = Connection::open(&path).unwrap();
    let rows: i64 = conn.query_row("SELECT count(*) FROM channel_state", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 1);
    assert!(conn.execute("INSERT INTO channel_state (channel, cursor) VALUES ('telegram', '1')", []).is_err());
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
    assert_eq!(store.schema_version().unwrap(), 25);
    assert_eq!(MIGRATIONS.len(), 25);
    set_offset(&store, 5);
    assert_eq!(offset(&store), 5);
}
