//! The search index service (SPEC section 72.5 to 72.7): rebuild, refresh, query. The ports hold the SQL and the disk.
//!
//! No query, snippet or document text reaches a log or an error value, except the invalid-request text that goes back to the caller.
//!
//! The index lives in its own file. Finished turns come from the main store in short reads of [`TURN_BATCH`] ids,
//! then go into the index file in one write transaction. The main store file is never held by the index.
//! Lock order: the service takes no tasks guard. The gate comes first, then the leaf store locks, one at a time.

use crate::errors::AppError;
use crate::ports::Clock;
use lobstah_core::search::{self, Hit, IndexRow, RawHit};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

/// One document on disk, from a metadata-only listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocMeta {
    /// The cleaned folder path, which is the lineage.
    pub folder: String,
    /// The folder name, which is the title.
    pub folder_name: String,
    pub file_name: String,
    /// The cleaned file path.
    pub path: String,
    /// Modified time in nanoseconds since the epoch.
    pub modified_ns: i64,
}

/// Reads documents under the tasks root. It never writes, creates, renames or deletes.
pub trait DocSource: Send + Sync {
    /// Lists `*.md` files directly inside each folder one level below `root`, with metadata only.
    /// A missing root is an empty list. A symlinked folder or file is skipped.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when the root exists and cannot be read.
    fn list(&self, root: &str) -> Result<Vec<DocMeta>, AppError>;

    /// The first [`search::DOC_MAX_BYTES`] bytes of a regular file, or `None` when it cannot be read.
    fn read(&self, root: &str, doc: &DocMeta) -> Option<String>;
}

/// A document ready to store. `row` is `None` for an empty or unreadable file.
#[derive(Clone, Debug, PartialEq)]
pub struct DocRows {
    pub path: String,
    pub modified_ns: i64,
    pub row: Option<IndexRow>,
}

/// Most turn ids read from the main store in one call.
pub const TURN_BATCH: usize = 500;

/// One finished turn with its task title, as the main store holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnData {
    pub id: i64,
    pub task: String,
    pub title: String,
    pub prompt: String,
    pub reply: String,
    pub started: String,
    pub ended: String,
}

/// Reads finished turns from the main store. Every call is one short read.
pub trait TurnSource: Send + Sync {
    /// The ids of all finished turns of existing tasks, in id order.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn finished_ids(&self) -> Result<Vec<i64>, AppError>;

    /// The finished turns with these ids, in id order. An id that is gone is skipped. `ids` has at most [`TURN_BATCH`] items.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn finished_turns(&self, ids: &[i64]) -> Result<Vec<TurnData>, AppError>;
}

/// The changes of one delta sync.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Delta {
    /// Finished turns that are not in the turn record.
    pub turns: Vec<TurnData>,
    /// Files to read again: their old rows go and the new row comes.
    pub upserts: Vec<DocRows>,
    /// Files in the record and no longer on disk.
    pub removed: Vec<String>,
}

/// The state record: the time of the last write and the row count after it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexState {
    pub rows: u64,
    pub written_at: String,
}

/// An engine row before ranking.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub kind: search::Kind,
    pub lineage: String,
    pub title: String,
    pub path: String,
    pub stamp: String,
    pub raw: f64,
    pub body_snippet: String,
    pub title_snippet: String,
}

/// Why a store call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreFail {
    /// The engine rejected the query. The text is its message.
    Syntax(String),
    Storage,
}

/// The index tables. Every method is one transaction.
pub trait SearchStore: Send + Sync {
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn state(&self) -> Result<IndexState, AppError>;

    /// The file record: path and modified time of each indexed document.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn known_files(&self) -> Result<Vec<(String, i64)>, AppError>;

    /// The ids in the turn record.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn known_turns(&self) -> Result<Vec<i64>, AppError>;

    /// Replaces the index, the turn record, the file record and the state in one immediate transaction.
    /// Returns the number of turn rows written.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn rebuild(&self, turns: &[TurnData], docs: &[DocRows], now: &str) -> Result<u64, AppError>;

    /// Applies the delta in one immediate transaction. Writes nothing and returns false when it is empty.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn apply_delta(&self, delta: &Delta, now: &str) -> Result<bool, AppError>;

    /// The best `rows` engine rows for a rewritten query, best first.
    ///
    /// # Errors
    ///
    /// Fails with [`StoreFail::Syntax`] for a query the engine rejects.
    fn find(&self, expr: &str, rows: usize) -> Result<Vec<Found>, StoreFail>;

    /// How many index rows (any kind) match `term` as one quoted phrase: its document frequency.
    ///
    /// # Errors
    ///
    /// Fails with [`StoreFail::Storage`] when the count cannot run.
    fn term_rows(&self, term: &str) -> Result<u64, StoreFail>;
}

/// Why a search call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchError {
    /// The caller sent a bad query. The text goes back to the caller.
    Invalid(String),
    Internal,
}

/// The result of `search.reindex`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reindexed {
    pub rows: u64,
    pub turns: u64,
    pub documents: u64,
    pub rebuilt_at: String,
}

/// The result of a query. `sync_error` is empty when the refresh worked.
#[derive(Clone, Debug, PartialEq)]
pub struct Queried {
    pub hits: Vec<Hit>,
    pub index_empty: bool,
    pub index_rows: u64,
    pub rebuilt_at: String,
    pub sync_error: String,
}

/// The fixed `sync_error` text of a refresh failure. It holds no path and no text.
fn sync_text(e: &AppError) -> &'static str {
    match e {
        AppError::Runtime => "the documents could not be read",
        _ => "the index could not be updated",
    }
}

/// The index with its one lock. The lock also holds the start second of the last refresh, for the throttle.
pub struct Search {
    store: Box<dyn SearchStore>,
    turns: Box<dyn TurnSource>,
    docs: Box<dyn DocSource>,
    clock: Box<dyn Clock>,
    root: Option<String>,
    gate: Mutex<Option<i64>>,
}

impl Search {
    /// `root` is the absolute tasks root. `None` means no documents are indexed.
    pub fn new(
        store: Box<dyn SearchStore>,
        turns: Box<dyn TurnSource>,
        docs: Box<dyn DocSource>,
        clock: Box<dyn Clock>,
        root: Option<String>,
    ) -> Self {
        Self { store, turns, docs, clock, root, gate: Mutex::new(None) }
    }

    /// Reads and builds one row per document. An empty or unreadable file has no row.
    fn read_docs(&self, metas: &[DocMeta], root: &str) -> Vec<DocRows> {
        let build = |m: &DocMeta| {
            let text = self.docs.read(root, m).unwrap_or_default();
            let row = search::doc_row(&m.folder, &m.folder_name, &m.path, &text, m.modified_ns);
            DocRows { path: m.path.clone(), modified_ns: m.modified_ns, row }
        };
        metas.iter().map(build).collect()
    }

    /// Reads the turns with these ids from the main store, [`TURN_BATCH`] ids a call.
    fn load_turns(&self, ids: &[i64]) -> Result<Vec<TurnData>, AppError> {
        let mut out = Vec::with_capacity(ids.len()); // no-mut: filled batch by batch
        for batch in ids.chunks(TURN_BATCH) {
            out.extend(self.turns.finished_turns(batch)?);
        }
        Ok(out)
    }

    fn listing(&self) -> Result<(Vec<DocMeta>, &str), AppError> {
        match self.root.as_deref() {
            Some(root) => Ok((self.docs.list(root)?, root)),
            None => Ok((Vec::new(), "")),
        }
    }

    fn rebuild_locked(&self, now: &str) -> Result<Reindexed, AppError> {
        let (metas, root) = self.listing()?;
        let docs = self.read_docs(&metas, root);
        let documents = u64::try_from(docs.iter().filter(|d| d.row.is_some()).count()).unwrap_or(0);
        let turn_data = self.load_turns(&self.turns.finished_ids()?)?;
        let turns = self.store.rebuild(&turn_data, &docs, now)?;
        Ok(Reindexed { rows: turns + documents, turns, documents, rebuilt_at: now.to_owned() })
    }

    /// Runs a full rebuild and resets the throttle. Waits for the lock.
    ///
    /// # Errors
    ///
    /// Fails with [`SearchError::Internal`] on any store or disk failure.
    pub fn reindex(&self) -> Result<Reindexed, SearchError> {
        let mut gate = self.gate.lock().map_err(|_| SearchError::Internal)?; // no-mut: the guard is assigned through
        let now = self.clock.now();
        *gate = search::epoch_secs(&now);
        self.rebuild_locked(&now).map_err(|_| SearchError::Internal)
    }

    /// The delta of 72.5: set difference of turns, then files against the file record.
    fn delta_locked(&self, now: &str) -> Result<(), AppError> {
        let (metas, root) = self.listing()?;
        let known: HashMap<String, i64> = self.store.known_files()?.into_iter().collect();
        let recorded: HashSet<i64> = self.store.known_turns()?.into_iter().collect();
        let missing: Vec<i64> = self.turns.finished_ids()?.into_iter().filter(|id| !recorded.contains(id)).collect();
        let turns = self.load_turns(&missing)?;
        let on_disk: Vec<&str> = metas.iter().map(|m| m.path.as_str()).collect();
        let removed: Vec<String> = known.keys().filter(|p| !on_disk.contains(&p.as_str())).cloned().collect();
        let changed: Vec<DocMeta> =
            metas.iter().filter(|m| known.get(&m.path) != Some(&m.modified_ns)).cloned().collect();
        // A file that was never indexed and is still empty is ignored.
        let upserts = self
            .read_docs(&changed, root)
            .into_iter()
            .filter(|d| d.row.is_some() || known.contains_key(&d.path))
            .collect();
        self.store.apply_delta(&Delta { turns, upserts, removed }, now).map(|_| ())
    }

    /// Refreshes the index (72.5), throttled to one a second. The clock starts when the refresh starts.
    fn refresh(&self) -> Result<(), AppError> {
        let mut gate = self.gate.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is assigned through
        let now = self.clock.now();
        let secs = search::epoch_secs(&now);
        if matches!((*gate, secs), (Some(last), Some(now_secs)) if now_secs - last < 1) {
            return Ok(());
        }
        *gate = secs;
        if self.store.state()?.rows == 0 { self.rebuild_locked(&now).map(|_| ()) } else { self.delta_locked(&now) }
    }

    /// The gate, taken without waiting. A held gate means a refresh is running and holds the store too.
    fn idle(&self) -> Result<MutexGuard<'_, Option<i64>>, SearchError> {
        self.gate.try_lock().map_err(|_| SearchError::Internal)
    }

    /// The document frequency of one term, with no refresh and no wait for a running one. A failed lookup is an error, so the caller can skip the term.
    ///
    /// # Errors
    ///
    /// Fails with [`SearchError::Internal`] on any store failure, or when a refresh is running.
    pub fn term_rows(&self, term: &str) -> Result<u64, SearchError> {
        let _idle = self.idle()?;
        self.store.term_rows(term).map_err(|_| SearchError::Internal)
    }

    /// The row count of the index, with no refresh and no wait for a running one.
    ///
    /// # Errors
    ///
    /// Fails with [`SearchError::Internal`] on any store failure, or when a refresh is running.
    pub fn index_rows(&self) -> Result<u64, SearchError> {
        let _idle = self.idle()?;
        self.store.state().map(|s| s.rows).map_err(|_| SearchError::Internal)
    }

    /// Refreshes, then runs the query. A refresh failure goes to `sync_error`, and the query still runs.
    ///
    /// # Errors
    ///
    /// Fails with [`SearchError::Invalid`] for an empty query or one the engine rejects, and with [`SearchError::Internal`].
    pub fn query(&self, text: &str, limit: usize, highlight: bool) -> Result<Queried, SearchError> {
        let query = text.trim();
        if query.is_empty() {
            return Err(SearchError::Invalid("no query".to_owned()));
        }
        let sync_error = self.refresh().err().map(|e| sync_text(&e).to_owned()).unwrap_or_default();
        self.read(query, limit, highlight, sync_error)
    }

    /// As `query`, but it reads the index as it is. It never refreshes and never waits for a running refresh.
    ///
    /// # Errors
    ///
    /// As `query`, and [`SearchError::Internal`] when a refresh is running.
    pub fn query_cached(&self, text: &str, limit: usize, highlight: bool) -> Result<Queried, SearchError> {
        let query = text.trim();
        if query.is_empty() {
            return Err(SearchError::Invalid("no query".to_owned()));
        }
        let _idle = self.idle()?;
        self.read(query, limit, highlight, String::new())
    }

    fn read(&self, query: &str, limit: usize, highlight: bool, sync_error: String) -> Result<Queried, SearchError> {
        let state = self.store.state().map_err(|_| SearchError::Internal)?;
        // no-mut: the fields fill in below
        let mut out =
            Queried { hits: Vec::new(), index_empty: false, index_rows: 0, rebuilt_at: String::new(), sync_error };
        if state.rows == 0 {
            out.index_empty = true;
            return Ok(out);
        }
        out.index_rows = state.rows;
        out.rebuilt_at = state.written_at;
        let found = self.store.find(&search::rewrite_query(query), search::scan_rows(limit)).map_err(|e| match e {
            StoreFail::Syntax(m) => SearchError::Invalid(search::invalid_message(query, search::engine_detail(&m))),
            StoreFail::Storage => SearchError::Internal,
        })?;
        let raw = found
            .into_iter()
            .map(|f| RawHit {
                snippet: search::pick_snippet(&f.body_snippet, &f.title_snippet, highlight),
                kind: f.kind,
                lineage: f.lineage,
                title: f.title,
                path: f.path,
                stamp: f.stamp,
                raw: f.raw,
            })
            .collect();
        out.hits = search::rank(raw, limit);
        Ok(out)
    }
}

#[cfg(test)]
#[path = "search_busy_tests.rs"]
mod busy_tests;
