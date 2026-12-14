//! The reads that must not wait: they give an error at once while a refresh holds the gate.

use super::*;
use std::time::{Duration, Instant};

struct Store;

impl SearchStore for Store {
    fn state(&self) -> Result<IndexState, AppError> {
        Ok(IndexState { rows: 5, written_at: "t".to_owned() })
    }
    fn known_files(&self) -> Result<Vec<(String, i64)>, AppError> {
        Err(AppError::Storage)
    }
    fn known_turns(&self) -> Result<Vec<i64>, AppError> {
        Err(AppError::Storage)
    }
    fn rebuild(&self, _: &[TurnData], _: &[DocRows], _: &str) -> Result<u64, AppError> {
        Err(AppError::Storage)
    }
    fn apply_delta(&self, _: &Delta, _: &str) -> Result<bool, AppError> {
        Err(AppError::Storage)
    }
    fn find(&self, _: &str, _: usize) -> Result<Vec<Found>, StoreFail> {
        Ok(Vec::new())
    }
    fn term_rows(&self, _: &str) -> Result<u64, StoreFail> {
        Ok(7)
    }
}

struct NoTurns;

impl TurnSource for NoTurns {
    fn finished_ids(&self) -> Result<Vec<i64>, AppError> {
        Ok(Vec::new())
    }
    fn finished_turns(&self, _: &[i64]) -> Result<Vec<TurnData>, AppError> {
        Ok(Vec::new())
    }
}

struct NoDocs;

impl DocSource for NoDocs {
    fn list(&self, _: &str) -> Result<Vec<DocMeta>, AppError> {
        Ok(Vec::new())
    }
    fn read(&self, _: &str, _: &DocMeta) -> Option<String> {
        None
    }
}

struct Fixed;

impl Clock for Fixed {
    fn now(&self) -> String {
        "2026-01-01T00:00:00Z".to_owned()
    }
}

fn search() -> Search {
    Search::new(Box::new(Store), Box::new(NoTurns), Box::new(NoDocs), Box::new(Fixed), None)
}

#[test]
fn the_cached_reads_work_while_idle() {
    let s = search();
    assert_eq!((s.term_rows("a"), s.index_rows()), (Ok(7), Ok(5)));
    assert!(s.query_cached("a", 3, false).is_ok());
}

#[test]
fn the_cached_reads_give_an_error_at_once_while_a_refresh_holds_the_gate() {
    let s = search();
    let _refreshing = s.gate.lock().unwrap();
    let start = Instant::now();
    assert_eq!(s.term_rows("a"), Err(SearchError::Internal));
    assert_eq!(s.index_rows(), Err(SearchError::Internal));
    assert_eq!(s.query_cached("a", 3, false).err(), Some(SearchError::Internal));
    assert!(start.elapsed() < Duration::from_secs(1));
}
