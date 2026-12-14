use std::fs;

use rusqlite::Connection;

use super::*;
use crate::fixture::{T1, T2, TestDir, go_db};

struct Fake(Result<bool, ()>);

impl Probe for Fake {
    fn any_session(&self) -> Result<bool, AppError> {
        self.0.map_err(|()| AppError::Runtime)
    }
}

fn opts(t: &TestDir, mode: Mode, on_invalid: OnInvalid) -> Options {
    Options { from: t.join("go.db"), state_dir: t.join("state"), socket: "lobstah".into(), mode, on_invalid }
}

fn source(extra: &str) -> TestDir {
    let t = TestDir::new();
    go_db(&t.join("go.db"), extra);
    t
}

fn apply(t: &TestDir) -> Result<Report, ImportError> {
    run(&opts(t, Mode::Apply, OnInvalid::Abort), &Fake(Ok(false)))
}

fn count(t: &TestDir, table: &str) -> i64 {
    let c = Connection::open(t.join("state").join("state.db")).unwrap();
    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[test]
fn an_import_writes_tasks_and_history_in_the_rust_form() {
    let t = source("");
    let before = fs::read(t.join("go.db")).unwrap();
    let report = apply(&t).unwrap();
    assert_eq!(report.lines(), ["tasks imported: 2", "history rows copied: 8", "tmux socket checked: lobstah"]);
    assert_eq!(count(&t, "tasks"), 2);
    assert_eq!(count(&t, "import_go_tasks"), 2);
    assert_eq!(count(&t, "import_go_turns"), 1);
    assert_eq!(count(&t, "import_go_daemon_state"), 1);
    let store = SqliteStore::open(&t.join("state").join("state.db")).unwrap();
    let tasks = store.list().unwrap();
    assert_eq!(tasks[0].id.as_str(), T1);
    assert_eq!(tasks[0].created_at, "2026-12-03T10:00:00Z");
    assert_eq!(tasks[0].launch_args, ["--effort", "low"]);
    assert!(tasks[0].claude_started, "the turn proves Claude started");
    assert_eq!(tasks[1].completed_at.as_deref(), Some("2026-12-03T11:05:00Z"));
    assert_eq!(fs::read(t.join("go.db")).unwrap(), before);
    let names: Vec<String> =
        fs::read_dir(t.join("state")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(names.iter().all(|n| n.starts_with("state.db")), "{names:?}");
}

#[test]
fn a_dry_run_prints_counts_and_writes_nothing() {
    let t = source("");
    let report = run(&opts(&t, Mode::DryRun, OnInvalid::Abort), &Fake(Ok(false))).unwrap();
    let lines = report.lines();
    assert_eq!(lines[0], "tasks: 2 rows");
    assert_eq!(lines.iter().filter(|l| l.starts_with("import_go_") && l.ends_with(" rows")).count(), 7);
    assert_eq!(lines.last().map(String::as_str), Some("dry run: nothing was written"));
    assert!(lines.contains(&"tmux socket checked: lobstah".to_owned()), "{lines:?}");
    assert!(!t.join("state").exists());
}

#[test]
fn a_second_import_is_refused_and_changes_nothing() {
    let t = source("");
    apply(&t).unwrap();
    assert!(matches!(apply(&t), Err(ImportError::HasTasks { count: 2, .. })));
    assert_eq!(count(&t, "tasks"), 2);
}

#[test]
fn leftover_import_tables_are_refused() {
    let t = source("");
    let db = t.join("state");
    fs::create_dir(&db).unwrap();
    drop(SqliteStore::open(&db.join("state.db")).unwrap());
    Connection::open(db.join("state.db")).unwrap().execute_batch("CREATE TABLE import_go_turns (a TEXT);").unwrap();
    assert!(matches!(apply(&t), Err(ImportError::HasImportTables { count: 1, .. })));
}

#[test]
fn a_tmux_session_or_a_tmux_fault_refuses_and_writes_nothing() {
    let t = source("");
    let o = opts(&t, Mode::Apply, OnInvalid::Abort);
    let e = run(&o, &Fake(Ok(true))).unwrap_err();
    assert!(e.to_string().contains("tmux session exists"), "{e}");
    assert!(matches!(run(&o, &Fake(Err(()))), Err(ImportError::TmuxFault(_))));
    assert!(!t.join("state").exists());
}

#[test]
fn a_working_turn_with_a_live_runtime_is_refused_but_interrupted_work_imports() {
    let t = source(&format!("UPDATE tasks SET turn_state = 'WORKING', runtime_state = 'LIVE' WHERE id = '{T1}';"));
    let e = apply(&t).unwrap_err();
    assert!(e.to_string().contains("working turn"), "{e}");
    assert!(!t.join("state").exists());
    let ok = source(&format!(
        "UPDATE tasks SET turn_state = 'WORKING', runtime_state = 'INTERRUPTED', recovery_state = 'INTERRUPTED_WORK' WHERE id = '{T1}';"
    ));
    apply(&ok).unwrap();
}

#[test]
fn an_invalid_task_aborts_the_whole_import_unless_skip_is_given() {
    let t = source(&format!("UPDATE runtimes SET tmux_session = 'bad name' WHERE task_id = '{T2}';"));
    assert!(matches!(apply(&t), Err(ImportError::Invalid { .. })));
    assert!(!t.join("state").join("state.db").exists());
    let report = run(&opts(&t, Mode::Apply, OnInvalid::Skip), &Fake(Ok(false))).unwrap();
    assert_eq!(report.tasks, 1);
    assert!(report.lines()[0].starts_with(&format!("skipped task {T2}: ")), "{:?}", report.lines());
    assert_eq!(count(&t, "tasks"), 1);
    assert_eq!(count(&t, "import_go_tasks"), 2, "history keeps every row");
}

#[test]
fn a_bad_source_is_refused_before_any_target_write() {
    let t = TestDir::new();
    let e = apply(&t).unwrap_err();
    assert_eq!(e.to_string(), format!("source {}: no such file", t.join("go.db").display()));
    fs::write(t.join("go.db"), "this is not a database\n").unwrap();
    assert!(apply(&t).unwrap_err().to_string().ends_with("not an SQLite database"));
    assert!(!t.join("state").exists());
}

fn plant_stale(t: &TestDir) -> std::path::PathBuf {
    let stale = t.join("state").join(".import-scratch-1");
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("source.db"), "x").unwrap();
    stale
}

#[test]
fn a_stale_scratch_directory_is_removed_by_a_run_and_by_a_refused_run() {
    let t = source("");
    let stale = plant_stale(&t);
    apply(&t).unwrap();
    assert!(!stale.exists());
    let refused = source("");
    let stale = plant_stale(&refused);
    let o = opts(&refused, Mode::Apply, OnInvalid::Abort);
    assert!(run(&o, &Fake(Ok(true))).is_err());
    assert!(!stale.exists());
}

#[test]
fn a_stale_scratch_symlink_is_removed_without_touching_its_target() {
    let t = source("");
    let keep = t.join("keep");
    fs::create_dir_all(&keep).unwrap();
    fs::write(keep.join("f"), "x").unwrap();
    fs::create_dir_all(t.join("state")).unwrap();
    let link = t.join("state").join(".import-scratch-9");
    std::os::unix::fs::symlink(&keep, &link).unwrap();
    apply(&t).unwrap();
    assert!(link.symlink_metadata().is_err());
    assert!(keep.join("f").is_file());
}

#[test]
fn the_dry_run_warns_about_a_hash_and_a_missing_cwd() {
    let t = source("UPDATE tasks SET root_cwd = '/no/such/#dir';");
    let report = run(&opts(&t, Mode::DryRun, OnInvalid::Abort), &Fake(Ok(false))).unwrap();
    assert!(!report.warnings.is_empty(), "{:?}", report.lines());
    assert_eq!(report.warnings.len(), 2, "{:?}", report.warnings);
    assert!(
        report.warnings.iter().all(|w| w.contains("contains #") && w.contains("does not exist")),
        "{:?}",
        report.warnings
    );
    assert!(report.lines().iter().any(|l| l.starts_with("warning: task ")));
}

fn pending_of(t: &TestDir, id: &str) -> Option<String> {
    let c = Connection::open(t.join("state").join("state.db")).unwrap();
    c.query_row("SELECT pending_title FROM tasks WHERE id = ?1", [id], |r| r.get(0)).unwrap()
}

#[test]
fn a_go_pending_title_is_carried_and_an_empty_one_becomes_null() {
    let t = source(&format!(
        "UPDATE tasks SET pending_title = 'Better' WHERE id = '{T1}'; UPDATE tasks SET pending_title = '' WHERE id = '{T2}';"
    ));
    apply(&t).unwrap();
    assert_eq!(pending_of(&t, T1).as_deref(), Some("Better"));
    assert_eq!(pending_of(&t, T2), None);
}

#[test]
fn a_source_without_the_pending_title_column_imports_as_null() {
    let t = source("ALTER TABLE tasks DROP COLUMN pending_title;");
    apply(&t).unwrap();
    assert_eq!((pending_of(&t, T1), pending_of(&t, T2)), (None, None));
    assert_eq!(count(&t, "tasks"), 2);
}

fn starred_of(t: &TestDir, id: &str) -> Option<String> {
    let c = Connection::open(t.join("state").join("state.db")).unwrap();
    c.query_row("SELECT starred_at FROM tasks WHERE id = ?1", [id], |r| r.get(0)).unwrap()
}

#[test]
fn a_go_star_is_carried_in_utc_seconds_and_a_plain_task_stays_null() {
    let t = source(&format!("UPDATE tasks SET starred_at = '2026-03-04T05:06:07.123456789+02:00' WHERE id = '{T1}';"));
    apply(&t).unwrap();
    assert_eq!(starred_of(&t, T1).as_deref(), Some("2026-03-04T03:06:07Z"));
    assert_eq!(starred_of(&t, T2), None);
}

#[test]
fn a_star_that_does_not_parse_is_kept_with_a_warning() {
    let t = source(&format!("UPDATE tasks SET starred_at = 'junk' WHERE id = '{T1}';"));
    let report = apply(&t).unwrap();
    assert!(starred_of(&t, T1).is_some());
    assert!(report.warnings.iter().any(|w| w.contains("starred_at")), "{:?}", report.warnings);
}

#[test]
fn a_source_without_the_starred_at_column_imports_as_null() {
    let t = source("ALTER TABLE tasks DROP COLUMN starred_at;");
    apply(&t).unwrap();
    assert_eq!((starred_of(&t, T1), starred_of(&t, T2)), (None, None));
    assert_eq!(count(&t, "tasks"), 2);
}
