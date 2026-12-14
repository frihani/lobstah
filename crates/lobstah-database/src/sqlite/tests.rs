use super::owner::{MAGIC, header_is_ours};
use super::rows::{decode_args, encode_args};
use super::*;
use lobstah_core::ids::{ClaudeSessionId, SessionName};
use lobstah_core::state::Recovery;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A test directory that is removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn db(&self) -> PathBuf {
        self.0.join("state.db")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch() -> Scratch {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!("db-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(name);
    fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

fn tid(n: u8) -> TaskId {
    TaskId::from_bytes([n; 16])
}

fn task(n: u8, title: &str) -> TaskRecord {
    let id = tid(n);
    TaskRecord {
        short_id: id.short_id(),
        tmux_session: SessionName::parse(&format!("lb-{}", id.short_id())).unwrap(),
        id,
        title: title.to_owned(),
        slug: "s".to_owned(),
        origin: "desktop".to_owned(),
        cwd: "/w".to_owned(),
        lifecycle: Lifecycle::Open,
        runtime: Runtime::Starting,
        turn: Turn::New,
        runtime_id: Some(RuntimeId::from_bytes([n; 16])),
        recovery: Recovery::None,
        claude_started: false,
        launch_args: Vec::new(),
        claude_session_id: ClaudeSessionId::from_bytes([n; 16]),
        created_at: "2030-01-01T00:00:00Z".to_owned(),
        updated_at: "2030-01-01T00:00:00Z".to_owned(),
        completed_at: None,
    }
}

#[test]
fn a_fresh_database_reaches_the_current_version() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    assert_eq!(store.list().unwrap(), vec![]);
}

#[test]
fn opening_twice_changes_nothing() {
    let dir = scratch();
    let path = dir.db();
    SqliteStore::open(&path).unwrap().insert(&task(1, "one")).unwrap();
    let again = SqliteStore::open(&path).unwrap();
    assert_eq!(again.schema_version().unwrap(), MIGRATIONS.len());
    assert_eq!(again.list().unwrap().len(), 1);
}

#[test]
fn a_newer_schema_is_refused() {
    let dir = scratch();
    let path = dir.db();
    drop(SqliteStore::open(&path).unwrap());
    Connection::open(&path).unwrap().execute_batch("PRAGMA user_version = 99").unwrap();
    assert!(matches!(SqliteStore::open(&path), Err(StoreError::TooNew { found: 99, .. })));
}

fn app_id(path: &Path) -> i64 {
    let conn = Connection::open(path).unwrap();
    conn.query_row("PRAGMA application_id", [], |r| r.get(0)).unwrap()
}

/// Length, mtime, mode and bytes of a file.
fn fingerprint(path: &Path) -> (u64, std::time::SystemTime, u32, Vec<u8>) {
    let meta = fs::metadata(path).unwrap();
    (meta.len(), meta.modified().unwrap(), meta.permissions().mode() & 0o777, fs::read(path).unwrap())
}

fn refused_and_unchanged(path: &Path) {
    fs::set_permissions(path, Permissions::from_mode(0o644)).unwrap();
    let before = fingerprint(path);
    let got = SqliteStore::open(path);
    assert!(matches!(&got, Err(StoreError::NotOurs(n)) if n == "state.db"), "{:?}", got.err());
    assert_eq!(fingerprint(path), before);
    assert_eq!(before.2, 0o644);
    let dir = path.parent().unwrap();
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1, "no side files");
}

#[test]
fn a_new_database_carries_the_application_id_and_version() {
    let dir = scratch();
    drop(SqliteStore::open(&dir.db()).unwrap());
    assert_eq!(app_id(&dir.db()), APPLICATION_ID);
    let again = SqliteStore::open(&dir.db()).unwrap();
    assert_eq!(again.schema_version().unwrap(), MIGRATIONS.len());
    let err = StoreError::NotOurs("x.db".to_owned()).to_string();
    assert_eq!(err, "this file is not a lobstah database: x.db");
}

#[test]
fn an_empty_existing_file_is_accepted() {
    let dir = scratch();
    fs::write(dir.db(), b"").unwrap();
    let store = SqliteStore::open(&dir.db()).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    assert_eq!(app_id(&dir.db()), APPLICATION_ID);
}

#[test]
fn a_foreign_table_with_version_zero_is_refused_and_left_alone() {
    let dir = scratch();
    let path = dir.db();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE tasks (x TEXT); INSERT INTO tasks VALUES ('keep')").unwrap();
    drop(conn);
    refused_and_unchanged(&path);
}

#[test]
fn a_foreign_wal_database_is_refused_and_gets_no_side_files() {
    let dir = scratch();
    let path = dir.db();
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE other (x TEXT); INSERT INTO other VALUES ('keep')")
        .unwrap();
    drop(conn);
    let side = |ext: &str| PathBuf::from(format!("{}{ext}", path.display()));
    assert!(!side("-wal").exists() && !side("-shm").exists(), "a clean close leaves no side files");
    refused_and_unchanged(&path);
    assert!(!side("-wal").exists() && !side("-shm").exists(), "the ownership check made side files");
}

#[test]
fn the_header_rule_reads_the_right_fields() {
    let blank = |id: u32, version: u32, cookie: u32| {
        let head: Vec<u8> = MAGIC.iter().copied().chain(std::iter::repeat_n(0u8, 84)).collect();
        let put = |h: Vec<u8>, at: usize, v: u32| -> Vec<u8> {
            h.iter()
                .enumerate()
                .map(|(i, b)| if (at..at + 4).contains(&i) { v.to_be_bytes()[i - at] } else { *b })
                .collect()
        };
        put(put(put(head, 68, id), 60, version), 40, cookie)
    };
    assert!(header_is_ours(&[]));
    assert!(header_is_ours(&blank(0x4C42_5352, 1, 3)));
    assert!(header_is_ours(&blank(0, 0, 0)));
    assert!(!header_is_ours(&blank(0, 0, 1)), "a schema without our id");
    assert!(!header_is_ours(&blank(0, 5, 0)), "a foreign user version");
    assert!(!header_is_ours(&blank(1234, 0, 0)), "another application id");
    assert!(!header_is_ours(b"short"));
    assert!(!header_is_ours(&[7u8; 100]), "not a SQLite file");
}

#[test]
fn a_different_application_id_is_refused_and_left_alone() {
    let dir = scratch();
    let path = dir.db();
    Connection::open(&path).unwrap().execute_batch("PRAGMA application_id = 1234").unwrap();
    refused_and_unchanged(&path);
}

#[test]
fn a_foreign_user_version_is_refused_and_left_alone() {
    let dir = scratch();
    let path = dir.db();
    Connection::open(&path).unwrap().execute_batch("PRAGMA user_version = 5").unwrap();
    refused_and_unchanged(&path);
}

#[test]
fn a_file_that_is_not_sqlite_is_refused_and_left_alone() {
    let dir = scratch();
    let path = dir.db();
    let noise: Vec<u8> =
        (0_u32..4096).map(|i| u8::try_from(i.wrapping_mul(2_654_435_761) >> 24).unwrap_or(7)).collect();
    fs::write(&path, noise).unwrap();
    refused_and_unchanged(&path);
}

#[test]
fn wal_and_foreign_keys_are_on() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    let conn = store.conn.lock().unwrap();
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    let fk: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
    assert_eq!((mode.as_str(), fk), ("wal", 1));
}

#[test]
fn insert_list_and_set_title_round_trip() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    let (a, b) = (task(1, "one"), task(2, "two"));
    store.insert(&a).unwrap();
    store.insert(&b).unwrap();
    assert_eq!(store.list().unwrap(), vec![a, b]);
    store.set_title(&tid(1), "renamed", "2031-01-01T00:00:00Z").unwrap();
    let got = &store.list().unwrap()[0];
    assert_eq!((got.title.as_str(), got.updated_at.as_str()), ("renamed", "2031-01-01T00:00:00Z"));
    assert_eq!(store.set_title(&tid(9), "x", "t"), Err(AppError::NotFound));
}

#[test]
fn set_lifecycle_and_delete_round_trip() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "one")).unwrap();
    store.insert(&task(2, "two")).unwrap();
    store.set_lifecycle(&tid(2), Lifecycle::Archived, "2031-01-01T00:00:00Z").unwrap();
    let got = store.list().unwrap();
    assert_eq!((got[0].lifecycle, got[1].lifecycle), (Lifecycle::Open, Lifecycle::Archived));
    assert_eq!(got[1].updated_at, "2031-01-01T00:00:00Z");
    store.delete(&tid(1)).unwrap();
    let left = store.list().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, tid(2));
    assert_eq!(store.delete(&tid(1)), Err(AppError::NotFound));
    assert_eq!(store.set_lifecycle(&tid(9), Lifecycle::Done, "t"), Err(AppError::NotFound));
}

#[test]
fn set_states_round_trips_and_reports_a_missing_id() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "one")).unwrap();
    store.set_states(&tid(1), Runtime::Live, Turn::Working, "2031-01-01T00:00:00Z").unwrap();
    let got = &store.list().unwrap()[0];
    assert_eq!(
        (got.runtime, got.turn, got.updated_at.as_str()),
        (Runtime::Live, Turn::Working, "2031-01-01T00:00:00Z")
    );
    assert_eq!(got.runtime_id, Some(RuntimeId::from_bytes([1; 16])));
    assert_eq!(store.set_states(&tid(9), Runtime::None, Turn::New, "t"), Err(AppError::NotFound));
}

#[test]
fn set_ended_round_trips_and_reports_a_missing_id() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "one")).unwrap();
    store.insert(&task(2, "two")).unwrap();
    store.set_ended(&tid(2), Lifecycle::Done, Runtime::None, Turn::Waiting, "2031-01-01T00:00:00Z").unwrap();
    let got = store.list().unwrap();
    assert_eq!((got[0].lifecycle, got[0].runtime, got[0].turn), (Lifecycle::Open, Runtime::Starting, Turn::New));
    assert_eq!((got[1].lifecycle, got[1].runtime, got[1].turn), (Lifecycle::Done, Runtime::None, Turn::Waiting));
    assert_eq!(got[1].updated_at, "2031-01-01T00:00:00Z");
    assert_eq!(store.set_ended(&tid(9), Lifecycle::Done, Runtime::None, Turn::New, "t"), Err(AppError::NotFound));
}

#[test]
fn migration_two_adds_the_runtime_id_and_renames_the_old_turn() {
    let dir = scratch();
    let path = dir.db();
    let conn = Connection::open(&path).unwrap();
    let first = format!("{}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 1;", MIGRATIONS[0]);
    conn.execute_batch(&first).unwrap();
    conn.execute_batch(
        "INSERT INTO tasks VALUES ('00000000-0000-4000-8000-000000000001','000000','t','sl','o','/w','OPEN','STARTING','NONE',\
         '00000000-0000-4000-8000-000000000002','lb-x','a','a')",
    )
    .unwrap();
    drop(conn);
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    let got = &store.list().unwrap()[0];
    assert_eq!((got.turn, got.runtime_id.as_ref()), (Turn::New, None));
}

#[test]
fn set_runtime_round_trips_and_reports_a_missing_id() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "one")).unwrap();
    let info = RuntimeInfo {
        runtime_id: Some(RuntimeId::from_bytes([9; 16])),
        runtime: Runtime::Paused,
        recovery: Recovery::Resumable,
        claude_started: true,
    };
    store.set_runtime(&tid(1), &info, "2031-01-01T00:00:00Z").unwrap();
    let got = &store.list().unwrap()[0];
    assert_eq!((got.runtime, got.recovery, got.claude_started), (Runtime::Paused, Recovery::Resumable, true));
    assert_eq!(got.runtime_id, info.runtime_id);
    assert_eq!(store.set_runtime(&tid(9), &info, "t"), Err(AppError::NotFound));
}

#[test]
fn migration_four_marks_live_or_past_new_rows_as_started() {
    let dir = scratch();
    let path = dir.db();
    let conn = Connection::open(&path).unwrap();
    let old = MIGRATIONS[..3].join("\n");
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 3;")).unwrap();
    conn.execute_batch(
        "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id, \
         tmux_session, created_at, updated_at) VALUES ('00000000-0000-4000-8000-000000000001','000001','t','sl1','o','/w','OPEN','LIVE','NEW','00000000-0000-4000-8000-000000000011','lb-1','a','a'),('00000000-0000-4000-8000-000000000002','000002','t','sl2','o','/w','OPEN','NONE','WAITING','00000000-0000-4000-8000-000000000012','lb-2','a','a'),('00000000-0000-4000-8000-000000000003','000003','t','sl3','o','/w','OPEN','NONE','NEW','00000000-0000-4000-8000-000000000013','lb-3','a','a')",
    )
    .unwrap();
    drop(conn);
    let got = SqliteStore::open(&path).unwrap().list().unwrap();
    assert_eq!((got[0].recovery, got[0].claude_started), (Recovery::None, true));
    assert!(got[1].claude_started, "a turn past NEW proves Claude ran");
    assert!(!got[2].claude_started, "a NEW turn with no live runtime proves nothing");
}

#[test]
fn a_duplicate_id_is_a_storage_error() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "one")).unwrap();
    assert_eq!(store.insert(&task(1, "again")), Err(AppError::Storage));
}

#[test]
fn a_duplicate_tmux_session_is_a_storage_error() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "one")).unwrap();
    let same_session = TaskRecord { tmux_session: task(1, "").tmux_session, ..task(2, "two") };
    assert_eq!(store.insert(&same_session), Err(AppError::Storage));
}

#[test]
fn the_database_and_its_wal_files_are_owner_only() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "one")).unwrap();
    for suffix in ["", "-wal", "-shm"] {
        let file = dir.0.join(format!("state.db{suffix}"));
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{}", file.display());
    }
}

#[test]
fn migration_five_gives_existing_rows_no_launch_arguments() {
    let dir = scratch();
    let path = dir.db();
    let conn = Connection::open(&path).unwrap();
    let old = MIGRATIONS[..4].join("\n");
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 4;")).unwrap();
    conn.execute_batch(
        "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id, \
         tmux_session, created_at, updated_at) VALUES ('00000000-0000-4000-8000-000000000001','000001','t','sl1','o','/w','OPEN','LIVE','NEW','00000000-0000-4000-8000-000000000011','lb-1','a','a')",
    )
    .unwrap();
    drop(conn);
    let got = SqliteStore::open(&path).unwrap().list().unwrap();
    assert!(got[0].launch_args.is_empty());
}

#[test]
fn launch_arguments_round_trip_including_an_empty_argument() {
    assert!(decode_args(&encode_args(&[])).is_empty());
    for args in
        [vec![String::new()], vec!["--effort".to_owned(), "low".to_owned()], vec!["a b".to_owned(), String::new()]]
    {
        assert_eq!(decode_args(&encode_args(&args)), args);
    }
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    let t = TaskRecord { launch_args: vec!["--effort".to_owned(), "low".to_owned()], ..task(1, "one") };
    store.insert(&t).unwrap();
    assert_eq!(store.list().unwrap()[0].launch_args, t.launch_args);
}

#[test]
fn migration_six_marks_existing_rows_promoted_and_promote_runs_once() {
    let dir = scratch();
    let path = dir.db();
    let conn = Connection::open(&path).unwrap();
    let old = MIGRATIONS[..5].join("\n");
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 5;")).unwrap();
    conn.execute_batch(
        "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id, \
         tmux_session, created_at, updated_at) VALUES ('00000000-0000-4000-8000-000000000001','000001','kept','sl1','o','/w','OPEN','LIVE','NEW','00000000-0000-4000-8000-000000000011','lb-1','a','a')",
    )
    .unwrap();
    drop(conn);
    let store = SqliteStore::open(&path).unwrap();
    assert_eq!(store.promote(&tid(1), "x", "y", "b"), Ok(false));
    assert_eq!(store.list().unwrap()[0].title, "kept");
    store.insert(&task(2, "dir")).unwrap();
    store.mark_provisional(&tid(2)).unwrap();
    assert_eq!(store.promote(&tid(2), "from prompt", "from-prompt", "b"), Ok(true));
    assert_eq!(store.promote(&tid(2), "again", "again", "c"), Ok(false));
    let all = store.list().unwrap();
    let got = all.iter().find(|t| t.id == tid(2)).unwrap();
    assert_eq!((got.title.as_str(), got.slug.as_str()), ("from prompt", "from-prompt"));
}

#[test]
fn a_rename_ends_the_provisional_state() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "dir")).unwrap();
    store.mark_provisional(&tid(1)).unwrap();
    store.set_title(&tid(1), "mine", "b").unwrap();
    assert_eq!(store.promote(&tid(1), "x", "y", "c"), Ok(false));
    assert_eq!(store.mark_provisional(&tid(9)), Err(AppError::NotFound));
}

#[test]
fn migration_seven_gives_old_rows_no_path_and_the_path_round_trips() {
    let dir = scratch();
    let path = dir.db();
    let conn = Connection::open(&path).unwrap();
    let old = MIGRATIONS[..6].join("\n");
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 6;")).unwrap();
    drop(conn);
    let store = SqliteStore::open(&path).unwrap();
    store.insert(&task(1, "one")).unwrap();
    store.insert(&task(2, "two")).unwrap();
    assert_eq!(store.task_paths(), Ok(vec![]));
    store.set_task_path(&tid(2), "/t/two").unwrap();
    assert_eq!(store.task_paths(), Ok(vec![(tid(2), "/t/two".to_owned())]));
    assert_eq!(store.set_task_path(&tid(9), "/x"), Err(AppError::NotFound));
    assert_eq!(store.list().unwrap().len(), 2);
}

fn reply_store() -> (Scratch, SqliteStore) {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "a")).unwrap();
    store.insert(&task(2, "b")).unwrap();
    (dir, store)
}

#[test]
fn replies_come_back_newest_first_and_only_the_newest_ten_stay_per_task() {
    let (_dir, store) = reply_store();
    for n in 0..12 {
        store.add_reply(&tid(1), &format!("r{n}"), "2030-01-01T00:00:00Z", 10).unwrap();
    }
    store.add_reply(&tid(2), "other", "2030-01-01T00:00:00Z", 10).unwrap();
    let mine = store.replies(&tid(1)).unwrap();
    assert_eq!(mine.len(), 10);
    assert_eq!((mine[0].as_str(), mine[9].as_str()), ("r11", "r2"));
    assert_eq!(store.replies(&tid(2)).unwrap(), ["other"]);
}

#[test]
fn deleting_a_task_deletes_its_replies_and_a_missing_task_stores_none() {
    let (_dir, store) = reply_store();
    store.add_reply(&tid(1), "x", "t", 10).unwrap();
    store.add_reply(&tid(2), "y", "t", 10).unwrap();
    store.delete(&tid(1)).unwrap();
    assert!(store.replies(&tid(1)).unwrap().is_empty());
    assert_eq!(store.replies(&tid(2)).unwrap(), ["y"]);
    assert_eq!(store.add_reply(&tid(9), "z", "t", 10), Err(AppError::Storage));
}

#[test]
fn migration_eight_adds_the_reply_table_to_a_version_seven_database() {
    let dir = scratch();
    let old = MIGRATIONS.iter().take(7).copied().collect::<Vec<_>>().join("\n");
    let conn = Connection::open(dir.db()).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 7;")).unwrap();
    drop(conn);
    let store = SqliteStore::open(&dir.db()).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    assert_eq!(MIGRATIONS.len(), 28);
    store.insert(&task(1, "a")).unwrap();
    store.add_reply(&tid(1), "x", "t", 10).unwrap();
    assert_eq!(store.replies(&tid(1)).unwrap(), ["x"]);
}

#[test]
fn migration_nine_adds_the_first_prompt_and_the_reply_delete_keeps_the_task() {
    let dir = scratch();
    let old = MIGRATIONS.iter().take(8).copied().collect::<Vec<_>>().join("\n");
    let conn = Connection::open(dir.db()).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 8;")).unwrap();
    drop(conn);
    let store = SqliteStore::open(&dir.db()).unwrap();
    assert_eq!(store.schema_version().unwrap(), 28);
    store.insert(&task(1, "a")).unwrap();
    assert_eq!(store.first_prompt(&tid(1)).unwrap(), "");
    store.set_first_prompt(&tid(1), "first").unwrap();
    store.set_first_prompt(&tid(1), "second").unwrap();
    assert_eq!(store.first_prompt(&tid(1)).unwrap(), "first");
    assert_eq!(store.first_prompt(&tid(2)), Err(AppError::NotFound));
    store.add_reply(&tid(1), "x", "t", 10).unwrap();
    store.delete_replies(&tid(1)).unwrap();
    assert!(store.replies(&tid(1)).unwrap().is_empty());
    assert_eq!(store.list().unwrap().len(), 1);
}

#[test]
fn is_imported_ignores_letter_case_of_the_history_id() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(0xab, "a")).unwrap();
    store.insert(&task(0xcd, "b")).unwrap();
    store.insert(&task(0xef, "c")).unwrap();
    let upper = tid(0xab).to_string().to_ascii_uppercase();
    let mixed: String = tid(0xcd)
        .to_string()
        .chars()
        .enumerate()
        .map(|(i, c)| if i % 2 == 0 { c.to_ascii_uppercase() } else { c })
        .collect();
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE import_go_tasks (id TEXT, task_path TEXT);
             INSERT INTO import_go_tasks VALUES ('{upper}', NULL);
             INSERT INTO import_go_tasks VALUES ('{mixed}', NULL);"
        ))
        .unwrap();
    assert!(store.is_imported(&tid(0xab)).unwrap(), "upper-case history id");
    assert!(store.is_imported(&tid(0xcd)).unwrap(), "mixed-case history id");
    assert!(!store.is_imported(&tid(0xef)).unwrap(), "no history row");
}

#[test]
fn migration_ten_and_adoption_use_the_import_table_and_the_empty_path() {
    let dir = scratch();
    let store = SqliteStore::open(&dir.db()).unwrap();
    store.insert(&task(1, "a")).unwrap();
    store.insert(&task(2, "b")).unwrap();
    assert!(store.adopt_candidates().unwrap().is_empty(), "no import table");
    assert!(!store.is_imported(&tid(1)).unwrap(), "no import table");
    store
        .conn
        .lock()
        .unwrap()
        .execute_batch(&format!(
            "CREATE TABLE import_go_tasks (id TEXT, task_path TEXT);
             INSERT INTO import_go_tasks VALUES ('{}', '/r/a');
             INSERT INTO import_go_tasks VALUES ('{}', NULL);",
            tid(1),
            tid(2)
        ))
        .unwrap();
    assert_eq!(store.adopt_candidates().unwrap(), [(tid(1), "/r/a".to_owned())]);
    assert!(store.is_imported(&tid(1)).unwrap() && store.is_imported(&tid(2)).unwrap());
    assert!(!store.is_imported(&tid(3)).unwrap());
    assert!(!store.is_adopted(&tid(1)).unwrap());
    store.adopt_path(&tid(1), "/r/a").unwrap();
    assert!(store.is_adopted(&tid(1)).unwrap() && !store.is_adopted(&tid(2)).unwrap());
    assert_eq!(store.task_paths().unwrap(), [(tid(1), "/r/a".to_owned())]);
    assert!(store.adopt_candidates().unwrap().is_empty());
    assert_eq!(store.adopt_path(&tid(1), "/r/other"), Err(AppError::NotFound));
    assert_eq!(store.is_adopted(&tid(3)), Err(AppError::NotFound));
}

#[test]
fn migration_fifteen_adds_the_activity_column_empty_for_old_tasks() {
    use lobstah_tasks::ActivityStore;
    let dir = scratch();
    let old = MIGRATIONS.iter().take(14).copied().collect::<Vec<_>>().join("\n");
    let conn = Connection::open(dir.db()).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 14;")).unwrap();
    conn.execute_batch(
        "INSERT INTO tasks (id, short_id, title, slug, origin, cwd, lifecycle, runtime, turn, claude_session_id, \
         tmux_session, created_at, updated_at) VALUES ('00000000-0000-4000-8000-000000000001','000001','t','sl1','o','/w','OPEN','LIVE','WAITING','00000000-0000-4000-8000-000000000011','lb-1','a','a');",
    )
    .unwrap();
    drop(conn);
    let store = SqliteStore::open(&dir.db()).unwrap();
    assert_eq!(store.schema_version().unwrap(), 28);
    let id = TaskId::parse("00000000-0000-4000-8000-000000000001").unwrap();
    assert_eq!(store.last_activity(&id).unwrap(), "", "an old task has no activity time");
    store.touch_activity(&id, "2030-01-02T03:04:05Z").unwrap();
    assert_eq!(store.last_activity(&id).unwrap(), "2030-01-02T03:04:05Z");
    assert_eq!(store.last_activity(&tid(9)).unwrap(), "", "a missing task reads empty");
}

#[test]
fn migration_26_adds_pending_title_and_keeps_every_task_row() {
    let dir = scratch();
    let old = MIGRATIONS.iter().take(25).copied().collect::<Vec<_>>().join("\n");
    let conn = Connection::open(dir.db()).unwrap();
    conn.execute_batch(&format!("{old}\nPRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = 25;")).unwrap();
    drop(conn);
    let first = SqliteStore::open(&dir.db()).unwrap();
    first.insert(&task(1, "a")).unwrap();
    first.insert(&task(2, "b")).unwrap();
    drop(first);
    let conn = Connection::open(dir.db()).unwrap();
    conn.execute_batch(
        "PRAGMA user_version = 25; ALTER TABLE tasks DROP COLUMN pending_title; ALTER TABLE tasks DROP COLUMN starred_at; \
         DROP INDEX idx_bet_forecasts_bet; DROP INDEX idx_bets_resolved; DROP INDEX idx_bets_open; \
         DROP TABLE bet_forecasts; DROP TABLE bets;",
    )
    .unwrap();
    drop(conn);
    let store = SqliteStore::open(&dir.db()).unwrap();
    assert_eq!(store.schema_version().unwrap(), 28);
    assert_eq!(store.list().unwrap().len(), 2);
    assert_eq!(store.pending_title(&tid(1)).unwrap(), None);
    store.set_pending_title(&tid(1), "X").unwrap();
    assert_eq!(store.pending_title(&tid(1)).unwrap().as_deref(), Some("X"));
    store.set_pending_title(&tid(1), "").unwrap();
    assert_eq!(store.pending_title(&tid(1)).unwrap(), None);
}
