use std::fs;

use rusqlite::Connection;

use super::*;
use crate::fixture::{GO_BETS_SCHEMA, T1, T2, TestDir, go_db};

struct Fake;

impl Probe for Fake {
    fn any_session(&self) -> Result<bool, AppError> {
        Ok(false)
    }
}

const B1: &str = "b0000000-0000-4000-8000-000000000001";
const B2: &str = "b0000000-0000-4000-8000-000000000002";
const B3: &str = "b0000000-0000-4000-8000-000000000003";

fn bets_sql() -> String {
    format!(
        "{GO_BETS_SCHEMA}
         INSERT INTO bets VALUES ('{B1}', 'claim one', 'risk', 0.7, '{T1}', '2026-12-01T10:00:00Z', '2026-12-09T00:00:00Z',
           NULL, NULL, NULL, NULL, 'a test fails');
         INSERT INTO bets VALUES ('{B2}', 'claim two', 'effort', 0.4, '{T2}', '2026-12-02T10:00:00Z', NULL,
           '2026-12-05T10:00:00Z', 1, 'held', NULL, '');
         INSERT INTO bets VALUES ('{B3}', 'claim three', 'architecture', 0.55, NULL, '2026-12-03T10:00:00Z', NULL,
           NULL, NULL, 'gone', '2026-12-04T10:00:00Z', '');
         INSERT INTO bet_forecasts (bet_id, confidence, stated_at, reason) VALUES
           ('{B1}', 0.6, '2026-12-01T10:00:00Z', ''), ('{B1}', 0.7, '2026-12-02T10:00:00Z', 'new facts'),
           ('{B2}', 0.4, '2026-12-02T10:00:00Z', ''), ('{B3}', 0.55, '2026-12-03T10:00:00Z', '');"
    )
}

fn opts(t: &TestDir, mode: Mode, on_invalid: OnInvalid) -> Options {
    Options { from: t.join("go.db"), state_dir: t.join("state"), socket: "lobstah".into(), mode, on_invalid }
}

fn target(t: &TestDir) -> Connection {
    Connection::open(t.join("state").join("state.db")).unwrap()
}

fn dump(c: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = c.prepare(sql).unwrap(); // no-mut: query_map needs &mut Statement
    let n = stmt.column_count();
    stmt.query_map([], |r| {
        Ok((0..n)
            .map(|i| format!("{:?}", r.get::<_, rusqlite::types::Value>(i).unwrap()))
            .collect::<Vec<_>>()
            .join("|"))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

const BET_SQL: &str = "SELECT id, claim, domain, confidence, task_id, opened_at, due_at, resolved_at, outcome, note, \
                       withdrawn_at, resolves FROM bets ORDER BY id";
const FORECAST_SQL: &str = "SELECT bet_id, confidence, stated_at, reason FROM bet_forecasts ORDER BY id";

#[test]
fn every_bet_and_forecast_is_carried_with_equal_values() {
    let t = TestDir::new();
    go_db(&t.join("go.db"), &bets_sql());
    let before = fs::read(t.join("go.db")).unwrap();
    let report = run(&opts(&t, Mode::Apply, OnInvalid::Abort), &Fake).unwrap();
    assert!(report.lines().contains(&"bets imported: 3".to_owned()), "{:?}", report.lines());
    assert!(report.lines().contains(&"bet forecasts imported: 4".to_owned()));
    let go = Connection::open(t.join("go.db")).unwrap();
    assert_eq!(dump(&target(&t), BET_SQL), dump(&go, BET_SQL));
    assert_eq!(dump(&target(&t), FORECAST_SQL), dump(&go, FORECAST_SQL));
    assert_eq!(fs::read(t.join("go.db")).unwrap(), before, "the Go file is only read");
}

#[test]
fn a_source_without_the_bets_tables_imports_as_before() {
    let t = TestDir::new();
    go_db(&t.join("go.db"), "");
    let report = run(&opts(&t, Mode::Apply, OnInvalid::Abort), &Fake).unwrap();
    assert_eq!(report.lines(), ["tasks imported: 2", "history rows copied: 8", "tmux socket checked: lobstah"]);
    assert_eq!(dump(&target(&t), "SELECT count(*) FROM bets"), ["Integer(0)"]);
}

#[test]
fn a_bet_on_a_skipped_task_keeps_its_data_and_loses_the_link() {
    let t = TestDir::new();
    let bad_task =
        "UPDATE runtimes SET tmux_session = 'bad name' WHERE task_id = '0a1b2c3d-0000-4000-8000-000000000002';";
    go_db(&t.join("go.db"), &format!("{}{bad_task}", bets_sql()));
    let report = run(&opts(&t, Mode::Apply, OnInvalid::Skip), &Fake).unwrap();
    assert_eq!(report.tasks, 1);
    assert!(report.lines().iter().any(|l| l.starts_with("bets with the task link cleared") && l.ends_with(": 1")));
    let rows = dump(&target(&t), "SELECT id, task_id, claim, outcome, note FROM bets ORDER BY id");
    assert!(rows[0].contains(T1));
    assert_eq!(rows[1], format!("Text({B2:?})|Null|Text(\"claim two\")|Integer(1)|Text(\"held\")"));
}

#[test]
fn a_forecast_without_a_bet_is_counted_and_reported() {
    let t = TestDir::new();
    let stray = "PRAGMA foreign_keys = OFF; INSERT INTO bet_forecasts (bet_id, confidence, stated_at) VALUES ('nope', 0.5, '2026-12-01T00:00:00Z');";
    go_db(&t.join("go.db"), &format!("{}{stray}", bets_sql()));
    let report = run(&opts(&t, Mode::Apply, OnInvalid::Abort), &Fake).unwrap();
    assert!(report.lines().contains(&"bet forecasts skipped (no such bet): 1".to_owned()));
    assert_eq!(dump(&target(&t), "SELECT count(*) FROM bet_forecasts"), ["Integer(4)"]);
}

#[test]
fn a_dry_run_shows_the_bet_counts_and_writes_nothing() {
    let t = TestDir::new();
    go_db(&t.join("go.db"), &bets_sql());
    let report = run(&opts(&t, Mode::DryRun, OnInvalid::Abort), &Fake).unwrap();
    assert!(report.lines().contains(&"bets imported: 3".to_owned()));
    assert!(!t.join("state").join("state.db").exists());
}

#[test]
fn a_bad_bet_row_rolls_the_whole_import_back() {
    let t = TestDir::new();
    let bad = "INSERT INTO bets VALUES ('b9', 'x', 'bogus', 0.5, NULL, '2026-12-06T00:00:00Z', NULL, NULL, NULL, NULL, NULL, '');";
    go_db(&t.join("go.db"), &format!("{}{bad}", bets_sql()));
    assert!(run(&opts(&t, Mode::Apply, OnInvalid::Abort), &Fake).is_err());
    let c = target(&t);
    assert_eq!(dump(&c, "SELECT count(*) FROM tasks"), ["Integer(0)"]);
    assert_eq!(dump(&c, "SELECT count(*) FROM bets"), ["Integer(0)"]);
    assert_eq!(dump(&c, "SELECT count(*) FROM sqlite_master WHERE name LIKE 'import_go_%'"), ["Integer(0)"]);
}

#[test]
fn a_go_file_without_bet_forecasts_gets_one_forecast_per_bet() {
    let t = TestDir::new();
    let full = bets_sql();
    let head = full.split("INSERT INTO bet_forecasts").next().unwrap();
    go_db(&t.join("go.db"), &format!("{head} DROP TABLE bet_forecasts;"));
    let report = run(&opts(&t, Mode::Apply, OnInvalid::Abort), &Fake).unwrap();
    assert!(
        report.lines().contains(&"bet forecasts backfilled (none in the Go file): 3".to_owned()),
        "{:?}",
        report.lines()
    );
    let rows = dump(&target(&t), "SELECT bet_id, confidence, stated_at, reason FROM bet_forecasts ORDER BY bet_id");
    assert_eq!(rows.len(), 3);
    assert!(rows[0].contains(B1) && rows[0].contains("0.7") && rows[0].contains("2026-12-01T10:00:00Z"), "{rows:?}");
    assert!(rows[1].contains("0.4") && rows[2].contains("0.55"), "{rows:?}");
}
