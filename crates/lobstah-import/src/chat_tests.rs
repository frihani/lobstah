use lobstah_core::channel::ids::{AreaId, ChannelName, ThreadId};
use lobstah_core::channel::surface::SurfaceRef;
use lobstah_database::{ChatImport, ImportSurface};
use lobstah_tasks::{ChannelState, ChannelSurfaces, SurfaceRow};
use rusqlite::Connection;

use super::*;
use crate::fixture::{T1, T2, TestDir, go_db};

struct Fake(bool);

impl Probe for Fake {
    fn any_session(&self) -> Result<bool, AppError> {
        Ok(self.0)
    }
}

const CHAT: i64 = -1_001_234_567_890;
const TG: ChannelName = ChannelName::from_static("telegram");
const STRANGER: &str = "0a1b2c3d-0000-4000-8000-0000000000ff";

fn topic(task: &str, thread: &str, title: &str, tail: &str) -> String {
    format!(
        "INSERT INTO telegram_topics (task_id, chat_id, thread_id, current_title, created_at, updated_at, closed_at, \
         topic_deleted_at) VALUES ('{task}', {CHAT}, {thread}, '{title}', '2026-12-03T10:00:00.5Z', '2026-12-03T10:05:00Z', {tail});"
    )
}

fn offset(value: &str) -> String {
    format!("INSERT INTO daemon_state VALUES ('telegram_update_offset', '{value}', '2026-12-03T10:00:00Z');")
}

fn source(extra: &str) -> TestDir {
    let t = TestDir::new();
    go_db(&t.join("go.db"), extra);
    t
}

fn opts(t: &TestDir, mode: Mode, on_invalid: OnInvalid) -> Options {
    Options { from: t.join("go.db"), state_dir: t.join("state"), socket: "lobstah".into(), mode, on_invalid }
}

fn apply(t: &TestDir) -> Result<Report, ImportError> {
    run(&opts(t, Mode::Apply, OnInvalid::Abort), &Fake(false))
}

fn store(t: &TestDir) -> SqliteStore {
    SqliteStore::open(&t.join("state").join("state.db")).unwrap()
}

fn rows(t: &TestDir, sql: &str) -> Vec<String> {
    let c = Connection::open(t.join("state").join("state.db")).unwrap();
    let mut stmt = c.prepare(sql).unwrap(); // no-mut: query_map needs &mut Statement
    stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap).collect()
}

fn both() -> String {
    format!(
        "{} {} {}",
        topic(T1, "77", "One", "NULL, NULL"),
        topic(T2, "78", "Two", "'2026-12-03T11:06:00Z', NULL"),
        offset("4242")
    )
}

#[test]
fn a_normal_and_a_closed_topic_become_surfaces_the_daemon_reads_back() {
    let t = source(&both());
    let report = apply(&t).unwrap();
    assert!(report.lines().contains(&"telegram surfaces: 2".to_owned()), "{:?}", report.lines());
    let store = store(&t);
    let at = |thread: i64| place(CHAT, thread);
    let one = store.surface(&TG, T1).unwrap().unwrap();
    let want = SurfaceRow {
        surface: at(77),
        title: "One".into(),
        closed: false,
        created_at: 1_796_292_000_000,
        recreate_ok_at: 0,
    };
    assert_eq!(one, want);
    let two = store.surface(&TG, T2).unwrap().unwrap();
    assert!(two.closed);
    assert_eq!(two.surface, at(78));
    assert_eq!(store.surface_thread(&TG, T1).unwrap(), Some(at(77)));
    assert_eq!(store.surface_thread(&TG, T2).unwrap(), None, "a closed surface has no open thread");
    assert_eq!(store.task_of_thread(&at(77)).unwrap().as_deref(), Some(T1));
    assert_eq!(
        rows(
            &t,
            "SELECT area_ref || '|' || thread_ref || '|' || header_ref || '|' || icon FROM channel_surfaces WHERE closed = 0"
        ),
        ["-1001234567890|77||0"]
    );
}

#[test]
fn rows_that_make_no_surface_are_skipped_and_counted() {
    let sql = format!(
        "{} {} {} {}",
        topic(T1, "77", "One", "NULL, '2026-12-04T00:00:00Z'"),
        topic(T2, "0", "Two", "NULL, NULL"),
        topic(STRANGER, "79", "Gone", "NULL, NULL"),
        "INSERT INTO telegram_topics (task_id, chat_id, thread_id, current_title, created_at, updated_at) \
         VALUES ('n1', NULL, 5, 'x', '2026-12-03T10:00:00Z', '2026-12-03T10:00:00Z'), \
         ('n2', 1, NULL, 'x', '2026-12-03T10:00:00Z', '2026-12-03T10:00:00Z');"
    );
    let t = source(&sql);
    let report = apply(&t).unwrap();
    let lines = report.lines();
    assert!(lines.contains(&"telegram surfaces: 0".to_owned()), "{lines:?}");
    assert!(lines.contains(&"telegram topic rows skipped: 5".to_owned()), "{lines:?}");
    assert!(rows(&t, "SELECT task_id FROM channel_surfaces").is_empty());
    assert_eq!(
        rows(&t, "SELECT CAST(count(*) AS TEXT) FROM import_go_telegram_topics"),
        ["5"],
        "history keeps every row"
    );
}

#[test]
fn a_topic_of_a_task_skipped_by_the_import_is_skipped() {
    let t = source(&format!("{} UPDATE runtimes SET tmux_session = 'bad name' WHERE task_id = '{T2}';", both()));
    let report = run(&opts(&t, Mode::Apply, OnInvalid::Skip), &Fake(false)).unwrap();
    assert!(report.lines().contains(&"telegram surfaces: 1".to_owned()), "{:?}", report.lines());
    assert!(report.lines().contains(&"telegram topic rows skipped: 1".to_owned()));
    assert_eq!(rows(&t, "SELECT task_id FROM channel_surfaces"), [T1]);
}

#[test]
fn the_go_offset_is_carried_as_the_next_update_id() {
    let t = source(&both());
    let report = apply(&t).unwrap();
    assert!(report.lines().contains(&"telegram offset: carried 4242".to_owned()), "{:?}", report.lines());
    assert_eq!(store(&t).cursor(&TG).unwrap().as_deref(), Some("4242"));
}

#[test]
fn a_missing_or_unusable_offset_is_not_carried() {
    for value in ["", "abc", "0", "-3"] {
        let t = source(&format!("{} {}", topic(T1, "77", "One", "NULL, NULL"), offset(value)));
        let report = apply(&t).unwrap();
        assert!(
            report.lines().iter().any(|l| l.starts_with("telegram offset: not carried")),
            "{value}: {:?}",
            report.lines()
        );
        assert_eq!(store(&t).cursor(&TG).unwrap(), None, "{value}");
    }
    let t = source(&topic(T1, "77", "One", "NULL, NULL"));
    assert!(apply(&t).unwrap().lines().iter().any(|l| l.contains("no offset row")));
    assert_eq!(store(&t).cursor(&TG).unwrap(), None);
}

#[test]
fn a_dry_run_reports_the_counts_and_writes_nothing() {
    let t = source(&both());
    let report = run(&opts(&t, Mode::DryRun, OnInvalid::Abort), &Fake(false)).unwrap();
    let lines = report.lines();
    assert!(lines.contains(&"telegram surfaces: 2".to_owned()), "{lines:?}");
    assert!(lines.contains(&"telegram topic rows skipped: 0".to_owned()), "{lines:?}");
    assert!(lines.contains(&"telegram offset: carried 4242".to_owned()), "{lines:?}");
    assert_eq!(lines.last().map(String::as_str), Some("dry run: nothing was written"));
    assert!(!t.join("state").exists());
}

#[test]
fn a_second_import_is_still_refused_and_the_surfaces_stay() {
    let t = source(&both());
    apply(&t).unwrap();
    assert!(matches!(apply(&t), Err(ImportError::HasTasks { count: 2, .. })));
    assert_eq!(rows(&t, "SELECT CAST(count(*) AS TEXT) FROM channel_surfaces"), ["2"]);
    assert_eq!(store(&t).cursor(&TG).unwrap().as_deref(), Some("4242"));
}

#[test]
fn a_failed_surface_write_leaves_no_task_table_or_cursor() {
    let t = source("");
    let state = t.join("state");
    std::fs::create_dir(&state).unwrap();
    let store = SqliteStore::open(&state.join("state.db")).unwrap();
    let at = place(CHAT, 5);
    let row = SurfaceRow { surface: at, title: String::new(), closed: false, created_at: 1, recreate_ok_at: 0 };
    let chat = ChatImport {
        surfaces: vec![ImportSurface { task_id: STRANGER.to_owned(), row, updated_at: 1 }],
        cursor: Some((TG, "9".to_owned())),
    };
    let snap = source::read(&t.join("go.db"), &state).unwrap();
    let plan = plan::build(&snap, OnInvalid::Abort).unwrap();
    assert!(store.import_all_with_chat(&plan.tasks, &snap.history, &chat).is_err());
    assert_eq!(store.import_state().unwrap(), (0, 0));
    assert_eq!(store.cursor(&TG).unwrap(), None);
}

fn place(chat: i64, thread: i64) -> SurfaceRef {
    SurfaceRef { channel: TG, area: AreaId::from_number(chat), thread: ThreadId::from_number(thread) }
}

fn run_no_chat(t: &TestDir, mode: Mode, on_invalid: OnInvalid) -> Result<Report, ImportError> {
    run_with(&opts(t, mode, on_invalid), &Fake(false), Chat::Leave)
}

#[test]
fn no_chat_writes_no_surface_and_no_cursor_but_copies_the_raw_tables() {
    let t = source(&both());
    let report = run_no_chat(&t, Mode::Apply, OnInvalid::Abort).unwrap();
    let lines = report.lines();
    assert!(lines.contains(&"telegram data left out: --no-chat".to_owned()), "{lines:?}");
    assert!(!lines.iter().any(|l| l.starts_with("telegram surfaces")), "{lines:?}");
    assert_eq!(rows(&t, "SELECT CAST(count(*) AS TEXT) FROM channel_surfaces"), ["0"]);
    assert_eq!(store(&t).cursor(&TG).unwrap(), None);
    assert_eq!(rows(&t, "SELECT CAST(count(*) AS TEXT) FROM import_go_telegram_topics"), ["2"]);
    assert_eq!(
        rows(&t, "SELECT key FROM import_go_daemon_state WHERE key = 'telegram_update_offset'"),
        ["telegram_update_offset"]
    );
    assert_eq!(rows(&t, "SELECT CAST(count(*) AS TEXT) FROM tasks"), ["2"]);
}

#[test]
fn no_chat_with_a_dry_run_writes_nothing_and_prints_the_line() {
    let t = source(&both());
    let lines = run_no_chat(&t, Mode::DryRun, OnInvalid::Abort).unwrap().lines();
    assert!(lines.contains(&"telegram data left out: --no-chat".to_owned()), "{lines:?}");
    assert_eq!(lines.last().map(String::as_str), Some("dry run: nothing was written"));
    assert!(!t.join("state").exists());
}

#[test]
fn no_chat_works_with_skip_invalid() {
    let t = source(&both());
    let report = run_no_chat(&t, Mode::Apply, OnInvalid::Skip).unwrap();
    assert!(report.lines().contains(&"telegram data left out: --no-chat".to_owned()));
    assert_eq!(rows(&t, "SELECT CAST(count(*) AS TEXT) FROM channel_surfaces"), ["0"]);
}

#[test]
fn the_default_import_still_carries_surfaces_and_cursor() {
    let t = source(&both());
    let report = apply(&t).unwrap();
    assert!(!report.lines().iter().any(|l| l.contains("left out")), "{:?}", report.lines());
    assert_eq!(rows(&t, "SELECT CAST(count(*) AS TEXT) FROM channel_surfaces"), ["2"]);
    assert_eq!(store(&t).cursor(&TG).unwrap().as_deref(), Some("4242"));
}
