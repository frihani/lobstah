//! The index file never changes another database: symlinks, directories and foreign databases are refused.

use super::*;

fn state_db(dir: &Scratch) -> PathBuf {
    let path = dir.0.join("state.db");
    drop(SqliteStore::open(&path).unwrap());
    path
}

fn version_and_tables(path: &Path) -> (i64, Vec<String>) {
    let c = Connection::open(path).unwrap();
    let v = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    // no-mut: query_map needs &mut
    let mut q = c.prepare("SELECT name FROM sqlite_master ORDER BY name").unwrap();
    let names = q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    (v, names)
}

#[test]
fn a_state_database_as_the_index_path_is_refused_and_unchanged() {
    let dir = scratch("guard-state");
    let path = state_db(&dir);
    let bytes = fs::read(&path).unwrap();
    let before = version_and_tables(&path);
    assert!(matches!(SearchDb::open(&path), Err(StoreError::NotOurs(_))));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert_eq!(version_and_tables(&path), before);
    assert!(before.1.iter().all(|n| !n.starts_with("search")));
}

#[test]
fn a_symlink_to_a_state_database_is_refused_and_both_stay() {
    let dir = scratch("guard-link");
    let target = state_db(&dir);
    let bytes = fs::read(&target).unwrap();
    let link = dir.0.join("search.db");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(matches!(SearchDb::open(&link), Err(StoreError::Io(_))));
    assert_eq!(fs::read(&target).unwrap(), bytes);
    assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
}

#[test]
fn a_directory_is_refused_and_stays() {
    let dir = scratch("guard-dir");
    let path = dir.0.join("search.db");
    fs::create_dir(&path).unwrap();
    assert!(matches!(SearchDb::open(&path), Err(StoreError::Io(_))));
    assert!(path.is_dir());
}

#[test]
fn a_foreign_database_with_tables_is_refused_and_a_fresh_path_works() {
    let dir = scratch("guard-foreign");
    let other = dir.0.join("other.db");
    Connection::open(&other).unwrap().execute_batch("CREATE TABLE t (x INTEGER); PRAGMA application_id = 7;").unwrap();
    let bytes = fs::read(&other).unwrap();
    assert!(matches!(SearchDb::open(&other), Err(StoreError::NotOurs(_))));
    assert_eq!(fs::read(&other).unwrap(), bytes);
    assert!(SearchDb::open(&dir.0.join("fresh.db")).is_ok());
}

#[test]
fn an_index_file_with_an_old_version_is_recreated() {
    let dir = scratch("guard-old");
    let path = dir.0.join("search.db");
    drop(SearchDb::open(&path).unwrap());
    Connection::open(&path).unwrap().execute_batch("PRAGMA user_version = 0").unwrap();
    let db = SearchDb::open(&path).unwrap();
    assert_eq!(db.state().unwrap(), IndexState::default());
}
