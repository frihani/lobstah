//! The search index: the engine check, the migration, rebuild, delta, throttle, query and file rules.

use super::*;
use lobstah_core::ids::{ClaudeSessionId, SessionName};
use lobstah_tasks::{Clock, DocMeta, DocSource, IndexState, Search, SearchError, SearchStore, StoreFail};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

mod freq;
mod guards;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let tail = format!("search-{name}-{}", std::process::id());
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(tail);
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

#[derive(Clone)]
struct Clk(Arc<Mutex<i64>>);

impl Clock for Clk {
    fn now(&self) -> String {
        lobstah_core::search::rfc3339(*self.0.lock().unwrap())
    }
}

type Files = Arc<Mutex<Vec<(DocMeta, String)>>>;

struct Docs(Files, Arc<AtomicBool>);

impl DocSource for Docs {
    fn list(&self, _: &str) -> Result<Vec<DocMeta>, AppError> {
        if self.1.load(Ordering::SeqCst) {
            return Err(AppError::Runtime);
        }
        Ok(self.0.lock().unwrap().iter().map(|(m, _)| m.clone()).collect())
    }

    fn read(&self, _: &str, doc: &DocMeta) -> Option<String> {
        self.0.lock().unwrap().iter().find(|(m, _)| m.path == doc.path).map(|(_, t)| t.clone())
    }
}

fn meta(folder: &str, file: &str, ns: i64) -> DocMeta {
    DocMeta {
        folder: format!("/r/{folder}"),
        folder_name: folder.to_owned(),
        file_name: file.to_owned(),
        path: format!("/r/{folder}/{file}"),
        modified_ns: ns,
    }
}

/// A change to the index file between two opens.
type Damage = fn(&Path);

struct Rig {
    dir: Scratch,
    store: SqliteStore,
    search: Search,
    now: Arc<Mutex<i64>>,
    files: Files,
    fail: Arc<AtomicBool>,
}

fn search_at(dir: &Path, now: &Arc<Mutex<i64>>, files: &Files, fail: &Arc<AtomicBool>, root: Option<&str>) -> Search {
    Search::new(
        Box::new(SearchDb::open(&dir.join("search.db")).unwrap()),
        Box::new(SqliteStore::open(&dir.join("state.db")).unwrap()),
        Box::new(Docs(Arc::clone(files), Arc::clone(fail))),
        Box::new(Clk(Arc::clone(now))),
        root.map(str::to_owned),
    )
}

fn rig(name: &str, root: Option<&str>) -> Rig {
    let dir = scratch(name);
    let (now, files, fail) = (Arc::new(Mutex::new(1_700_000_000)), Files::default(), Arc::new(AtomicBool::new(false)));
    let search = search_at(&dir.0, &now, &files, &fail, root);
    Rig { store: SqliteStore::open(&dir.0.join("state.db")).unwrap(), dir, search, now, files, fail }
}

impl Rig {
    fn turn(&self, n: u8, prompt: &str, reply: Option<&str>) {
        self.store.open_turn(&tid(n), prompt, "2026-01-01T00:00:00Z").unwrap();
        if reply.is_some() {
            self.store.close_turn(&tid(n), reply, "2026-01-01T00:00:05Z").unwrap();
        }
    }

    /// Closes the index, runs `change` on its file, and opens the service again.
    fn reopen(&mut self, root: Option<&str>, change: impl FnOnce(&Path)) {
        self.search = search_at(&self.dir.0, &self.now, &self.files, &self.fail, None);
        change(&self.dir.0.join("search.db"));
        self.search = search_at(&self.dir.0, &self.now, &self.files, &self.fail, root);
    }

    fn wait(&self, secs: i64) {
        *self.now.lock().unwrap() += secs;
    }

    fn hits(&self, q: &str) -> Vec<(String, String)> {
        let out = self.search.query(q, 20, false).unwrap();
        out.hits.into_iter().map(|h| (h.kind.as_str().to_owned(), h.lineage)).collect()
    }
}

#[test]
fn the_bundled_engine_has_fts5_porter_bm25_and_snippet() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE VIRTUAL TABLE t USING fts5(title, body, tokenize = 'porter unicode61');
         INSERT INTO t (title, body) VALUES ('x', 'the database migration plan');",
    )
    .unwrap();
    let (rank, snip): (f64, String) = conn
        .query_row("SELECT bm25(t), snippet(t, 1, '[', ']', ' ... ', 18) FROM t WHERE t MATCH 'migrating'", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap();
    assert!(rank < 0.0);
    assert_eq!(snip, "the database [migration] plan");
}

#[test]
fn the_index_file_starts_empty_at_version_one_and_state_db_has_no_index_tables() {
    let dir = scratch("own-file");
    let db = SearchDb::open(&dir.0.join("search.db")).unwrap();
    assert_eq!(db.state().unwrap(), IndexState::default());
    drop(db);
    let index = Connection::open(dir.0.join("search.db")).unwrap();
    let v: i64 = index.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(v, 1);
    let mode = fs::metadata(dir.0.join("search.db")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let store = SqliteStore::open(&dir.0.join("state.db")).unwrap();
    assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len());
    let conn = store.conn.lock().unwrap();
    let n: i64 =
        conn.query_row("SELECT count(*) FROM sqlite_master WHERE name LIKE 'search%'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0);
}

#[test]
fn an_open_index_transaction_never_blocks_a_write_to_the_main_store() {
    let r = rig("no-block", Some("/r"));
    r.store.insert(&task(1, "Alpha")).unwrap();
    let held = Connection::open(r.dir.0.join("search.db")).unwrap();
    held.execute_batch("BEGIN IMMEDIATE; DELETE FROM search_index;").unwrap();
    let start = Instant::now();
    r.store.open_turn(&tid(1), "while the rebuild runs", "2026-01-01T00:00:00Z").unwrap();
    r.store.set_states(&tid(1), Runtime::Live, Turn::Working, "2026-01-01T00:00:01Z").unwrap();
    assert!(start.elapsed() < Duration::from_millis(500), "a hook write waited {:?}", start.elapsed());
    held.execute_batch("COMMIT").unwrap();
}

#[test]
fn a_missing_garbage_or_unknown_version_index_file_is_recreated_and_rebuilt() {
    // no-mut: reopen replaces the service
    let mut r = rig("recreate", Some("/r"));
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.turn(1, "migrating the database", Some("ok"));
    r.files.lock().unwrap().push((meta("f", "a.md", 1), "gardening notes".to_owned()));
    let want = (r.hits("migration"), r.hits("gardening"));
    assert_eq!((want.0.len(), want.1.len()), (1, 1));
    let state_before = fs::read(r.dir.0.join("state.db")).unwrap().len();
    let cases: [(&str, Damage); 3] = [
        ("missing", |p| fs::remove_file(p).unwrap()),
        ("garbage", |p| fs::write(p, vec![7u8; 4096]).unwrap()),
        ("version", |p| {
            let c = Connection::open(p).unwrap();
            c.execute_batch("PRAGMA user_version = 99; CREATE TABLE other (x INTEGER);").unwrap();
        }),
    ];
    for (name, change) in cases {
        r.reopen(Some("/r"), change);
        assert_eq!(r.search.query("migration", 20, false).unwrap().index_rows, 3, "{name}");
        assert_eq!((r.hits("migration"), r.hits("gardening")), want, "{name}");
    }
    assert!(fs::read(r.dir.0.join("state.db")).unwrap().len() >= state_before, "state.db was kept");
}

#[test]
fn a_refresh_failure_still_answers_with_a_fixed_sync_error() {
    let r = rig("sync-fail", Some("/r"));
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.turn(1, "gardening plans", Some("ok"));
    assert_eq!(r.hits("gardening").len(), 1);
    r.fail.store(true, Ordering::SeqCst);
    r.wait(2);
    let out = r.search.query("gardening", 20, false).unwrap();
    assert_eq!(out.hits.len(), 1, "the query still runs on the old index");
    assert_eq!(out.sync_error, "the documents could not be read");
    assert!(!out.sync_error.contains("terminal"));
    r.fail.store(false, Ordering::SeqCst);
    r.wait(2);
    assert_eq!(r.search.query("gardening", 20, false).unwrap().sync_error, "");
}

#[test]
fn only_an_fts5_message_is_an_invalid_query() {
    use rusqlite::ffi::Error as Code;
    let err = |code: i32, msg: &str| rusqlite::Error::SqliteFailure(Code::new(code), Some(msg.to_owned()));
    assert_eq!(
        super::search::fail(&err(1, "fts5: syntax error near \"\"")),
        StoreFail::Syntax("fts5: syntax error near \"\"".to_owned())
    );
    assert_eq!(
        super::search::fail(&err(1, "unterminated string")),
        StoreFail::Syntax("unterminated string".to_owned())
    );
    assert_eq!(super::search::fail(&err(5, "database is locked")), StoreFail::Storage);
    assert_eq!(super::search::fail(&err(11, "database disk image is malformed")), StoreFail::Storage);
    assert_eq!(super::search::fail(&rusqlite::Error::InvalidQuery), StoreFail::Storage);
    let r = rig("kinds", None);
    r.store.insert(&task(1, "A")).unwrap();
    r.turn(1, "words", Some("more"));
    for bad in ["\"x", "a AND", "(a", "NEAR(a"] {
        assert!(matches!(r.search.query(bad, 20, false), Err(SearchError::Invalid(_))), "{bad}");
    }
    let db = SearchDb::open(&r.dir.0.join("search.db")).unwrap();
    db.conn.lock().unwrap().execute_batch("DROP TABLE search_index").unwrap();
    assert_eq!(db.find("words", 5).unwrap_err(), StoreFail::Storage);
}

#[test]
fn a_rebuild_counts_rows_skips_open_turns_and_is_idempotent() {
    let r = rig("rebuild", Some("/r"));
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.turn(1, "fix login", Some("done"));
    r.turn(1, "only a prompt", None);
    r.turn(1, "pending work", None);
    r.store.close_turn(&tid(1), Some("late"), "x").unwrap();
    r.turn(1, "open turn here", None);
    r.files.lock().unwrap().push((meta("f", "a.md", 5), "doc text".to_owned()));
    r.files.lock().unwrap().push((meta("f", "b.md", 6), "  \n".to_owned()));
    let first = r.search.reindex().unwrap();
    assert_eq!((first.turns, first.documents, first.rows), (5, 1, 6));
    let again = r.search.reindex().unwrap();
    assert_eq!((again.turns, again.documents, again.rows), (5, 1, 6));
    assert!(r.hits("open").is_empty(), "an open turn is not indexed");
    assert_eq!(r.hits("login").len(), 1);
}

#[test]
fn the_first_query_builds_and_an_empty_index_reports_never_built() {
    let r = rig("never", None);
    let out = r.search.query("anything", 20, false).unwrap();
    assert!(out.index_empty && out.hits.is_empty() && out.index_rows == 0);
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.turn(1, "migrating the database", Some("ok"));
    r.wait(2);
    let out = r.search.query("migration", 20, false).unwrap();
    assert!(!out.index_empty && out.hits.len() == 1 && out.index_rows == 2, "{out:?}");
}

#[test]
fn the_delta_adds_a_turn_after_the_throttle_and_not_inside_it() {
    let r = rig("throttle", None);
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.turn(1, "first words", Some("reply"));
    assert_eq!(r.hits("first").len(), 1);
    r.turn(1, "second words", Some("reply"));
    assert!(r.hits("second").is_empty(), "inside the 1 second window");
    r.wait(1);
    assert_eq!(r.hits("second").len(), 1);
    let written = r.search.query("second", 20, false).unwrap().rebuilt_at;
    r.wait(5);
    assert_eq!(r.search.query("second", 20, false).unwrap().rebuilt_at, written, "no change, no write");
}

#[test]
fn the_delta_follows_the_file_rules() {
    let r = rig("files", Some("/r"));
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.turn(1, "seed", Some("seed"));
    r.files.lock().unwrap().push((meta("f", "a.md", 1), "old words".to_owned()));
    r.search.reindex().unwrap();
    assert_eq!(r.hits("old"), [("doc".to_owned(), "/r/f".to_owned())]);
    // A changed file: old text gone, new text found, one copy.
    r.files.lock().unwrap()[0] = (meta("f", "a.md", 2), "fresh words".to_owned());
    r.wait(2);
    assert!(r.hits("old").is_empty());
    assert_eq!(r.hits("fresh").len(), 1);
    // A file never indexed and empty is ignored. A new file is found.
    r.files.lock().unwrap().push((meta("g", "e.md", 3), String::new()));
    r.files.lock().unwrap().push((meta("g", "n.md", 3), "newcomer".to_owned()));
    r.wait(2);
    assert_eq!(r.hits("newcomer").len(), 1);
    assert_eq!(r.search.query("newcomer", 20, false).unwrap().index_rows, 4);
    // An indexed file that is now empty loses its rows.
    r.files.lock().unwrap()[2] = (meta("g", "n.md", 4), String::new());
    r.wait(2);
    assert!(r.hits("newcomer").is_empty());
    // A removed file is gone.
    r.files.lock().unwrap().remove(0);
    r.wait(2);
    assert!(r.hits("fresh").is_empty());
}

#[test]
fn query_rules_hold_for_phrases_prefix_keys_weights_and_folding() {
    let r = rig("query", None);
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.store.insert(&task(2, "Beta")).unwrap();
    r.turn(1, "ticket AB-1234 broke the nightly build", Some("nightly build fixed"));
    r.turn(2, "unrelated", Some("zebra crossing zebra"));
    r.turn(2, "zebra", Some("other"));
    assert_eq!(r.hits("AB-1234").len(), 1);
    assert_eq!(r.hits("\"nightly build\"").len(), 1);
    assert_eq!(r.hits("nightly AND zebra").len(), 0);
    assert_eq!(r.hits("nightly OR zebra").len(), 2);
    assert_eq!(r.hits("nightly NOT build").len(), 0);
    assert_eq!(r.hits("nigh*").len(), 1);
    let both = r.hits("zebra");
    assert_eq!(both, [("prompt".to_owned(), tid(2).to_string())], "one hit per lineage, the prompt wins");
    let limited = r.search.query("nightly OR zebra", 1, false).unwrap();
    assert_eq!(limited.hits.len(), 1);
}

#[test]
fn a_bad_query_is_invalid_and_an_empty_one_has_no_query() {
    let r = rig("bad", None);
    r.store.insert(&task(1, "A")).unwrap();
    r.turn(1, "words", Some("more"));
    assert_eq!(r.search.query("  ", 20, false).unwrap_err(), SearchError::Invalid("no query".to_owned()));
    let SearchError::Invalid(text) = r.search.query("\"x", 20, false).unwrap_err() else { panic!("not invalid") };
    assert!(text.starts_with("\"\\\"x\" is not a valid search: "), "{text}");
    assert!(text.ends_with(" (AND, OR, NOT and \"quoted phrases\" are supported)"), "{text}");
    assert!(!text.contains("fts5:"));
}

#[test]
fn markers_appear_only_with_highlight_and_stored_markers_are_removed() {
    let r = rig("marks", None);
    r.store.insert(&task(1, "Alpha")).unwrap();
    r.turn(1, "plain\u{1}text about\u{2} gardens\n  and more", Some("x"));
    let plain = r.search.query("gardens", 20, false).unwrap();
    assert_eq!(plain.hits[0].snippet, "plaintext about gardens and more");
    let marked = r.search.query("gardens", 20, true).unwrap();
    assert!(marked.hits[0].snippet.contains("\u{1}gardens\u{2}"), "{:?}", marked.hits[0].snippet);
    assert_eq!(marked.hits[0].snippet.matches('\u{1}').count(), 1);
}
