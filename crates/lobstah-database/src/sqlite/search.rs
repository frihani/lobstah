//! The search index tables (SPEC 72.4): the FTS5 rows, the turn record, the file record and the state record.
//! Every method is one transaction. The text is stored as received (decision 27) and never logged.

use super::{SearchDb, SqliteStore};
use lobstah_core::search::{self, IndexRow, Kind};
use lobstah_tasks::{AppError, Delta, DocRows, Found, IndexState, SearchStore, StoreFail, TurnData, TurnSource};
use rusqlite::{Connection, Transaction, TransactionBehavior, params, params_from_iter};

/// Finished turns of existing tasks. A turn with no task has no row (72.3 rule 4).
const FINISHED: &str = "SELECT t.id, t.task_id, k.title, t.prompt, t.reply, t.started_at, t.ended_at
    FROM turns t JOIN tasks k ON k.id = t.task_id WHERE t.state <> 'IN_PROGRESS'";

fn storage<E>(_: E) -> AppError {
    AppError::Storage
}

fn insert_row(tx: &Transaction<'_>, r: &IndexRow) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO search_index (title, body, kind, lineage, weight, path, stamp) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![r.title, r.body, r.kind.as_str(), r.lineage, r.kind.weight(), r.path, r.stamp],
    )
    .map(|_| ())
}

/// Adds the rows of these turns and records their ids. Returns the rows written.
fn add_turns(tx: &Transaction<'_>, turns: &[TurnData]) -> rusqlite::Result<u64> {
    let mut written = 0; // no-mut: a running count
    for t in turns {
        for row in search::turn_rows(&t.task, &t.title, &t.prompt, &t.reply, &t.started, &t.ended) {
            insert_row(tx, &row)?;
            written += 1;
        }
        tx.execute("INSERT INTO search_turns (turn_id) VALUES (?1)", params![t.id])?;
    }
    Ok(written)
}

fn add_doc(tx: &Transaction<'_>, d: &DocRows) -> rusqlite::Result<()> {
    let Some(row) = &d.row else { return Ok(()) };
    insert_row(tx, row)?;
    tx.execute("INSERT INTO search_files (path, modified_ns) VALUES (?1, ?2)", params![d.path, d.modified_ns])
        .map(|_| ())
}

fn drop_path(tx: &Transaction<'_>, path: &str) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM search_index WHERE path = ?1", params![path])?;
    tx.execute("DELETE FROM search_files WHERE path = ?1", params![path]).map(|_| ())
}

fn write_state(tx: &Transaction<'_>, now: &str) -> rusqlite::Result<()> {
    let rows: i64 = tx.query_row("SELECT count(*) FROM search_index", [], |r| r.get(0))?;
    tx.execute("INSERT OR REPLACE INTO search_state (id, written_at, row_count) VALUES (1, ?1, ?2)", params![now, rows])
        .map(|_| ())
}

/// A write transaction that takes the index file's write lock at once.
fn immediate(conn: &Connection) -> rusqlite::Result<Transaction<'_>> {
    Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
}

fn rebuild(conn: &Connection, turns: &[TurnData], docs: &[DocRows], now: &str) -> rusqlite::Result<u64> {
    let tx = immediate(conn)?;
    tx.execute_batch("DELETE FROM search_index; DELETE FROM search_turns; DELETE FROM search_files;")?;
    let written = add_turns(&tx, turns)?;
    docs.iter().try_for_each(|d| add_doc(&tx, d))?;
    write_state(&tx, now)?;
    tx.commit()?;
    Ok(written)
}

fn delta(conn: &Connection, d: &Delta, now: &str) -> rusqlite::Result<bool> {
    if d.turns.is_empty() && d.upserts.is_empty() && d.removed.is_empty() {
        return Ok(false);
    }
    let tx = immediate(conn)?;
    d.removed.iter().try_for_each(|p| drop_path(&tx, p))?;
    for up in &d.upserts {
        drop_path(&tx, &up.path)?;
        add_doc(&tx, up)?;
    }
    add_turns(&tx, &d.turns)?;
    write_state(&tx, now)?;
    tx.commit()?;
    Ok(true)
}

fn find(conn: &Connection, expr: &str, rows: usize) -> Result<Vec<Found>, StoreFail> {
    // A prepare error (a missing table, a bad statement) is a storage failure. The query text is not parsed yet.
    // no-mut: query_map needs &mut Statement
    let mut stmt = conn
        .prepare(
            "SELECT kind, lineage, title, path, stamp, bm25(search_index),
                snippet(search_index, 1, char(1), char(2), ?3, ?4), highlight(search_index, 0, char(1), char(2))
         FROM search_index WHERE search_index MATCH ?1 ORDER BY rank LIMIT ?2",
        )
        .map_err(|_| StoreFail::Storage)?;
    let limit = i64::try_from(rows).unwrap_or(i64::MAX);
    let mapped = stmt
        .query_map(params![expr, limit, search::SNIPPET_GAP, search::SNIPPET_TOKENS], |r| {
            let kind: String = r.get(0)?;
            Ok(Found {
                kind: Kind::parse(&kind).ok_or(rusqlite::Error::InvalidQuery)?,
                lineage: r.get(1)?,
                title: r.get(2)?,
                path: r.get(3)?,
                stamp: r.get(4)?,
                raw: r.get(5)?,
                body_snippet: r.get(6)?,
                title_snippet: r.get(7)?,
            })
        })
        .map_err(|e| fail(&e))?;
    mapped.collect::<Result<Vec<_>, _>>().map_err(|e| fail(&e))
}

/// The engine parses the MATCH text when the statement runs. It rejects a bad query with a plain
/// SQLITE_ERROR and a message, such as `fts5: syntax error` or `unterminated string`.
/// Any other code (busy, corrupt, I/O) is a storage failure. A prepare error never reaches here.
pub(super) fn fail(e: &rusqlite::Error) -> StoreFail {
    match e {
        rusqlite::Error::SqliteFailure(f, Some(msg)) if f.code == rusqlite::ErrorCode::Unknown => {
            StoreFail::Syntax(msg.clone())
        }
        _ => StoreFail::Storage,
    }
}

/// Document frequency, as Go `TermDocFreq`: every row that matches the term as one quoted phrase.
/// A double quote inside the term is doubled, so the phrase cannot end early. Go does not escape, and its terms hold none.
fn term_rows(conn: &Connection, term: &str) -> Result<u64, StoreFail> {
    let phrase = format!("\"{}\"", term.replace('"', "\"\""));
    let n: i64 = conn
        .query_row("SELECT count(*) FROM search_index WHERE search_index MATCH ?1", params![phrase], |r| r.get(0))
        .map_err(|e| fail(&e))?;
    Ok(u64::try_from(n).unwrap_or(0))
}

impl TurnSource for SqliteStore {
    fn finished_ids(&self) -> Result<Vec<i64>, AppError> {
        let conn = self.conn.lock().map_err(storage)?;
        let sql =
            "SELECT t.id FROM turns t JOIN tasks k ON k.id = t.task_id WHERE t.state <> 'IN_PROGRESS' ORDER BY t.id";
        let mut stmt = conn.prepare(sql).map_err(storage)?; // no-mut: query_map needs &mut Statement
        let rows = stmt.query_map([], |r| r.get(0)).map_err(storage)?;
        rows.collect::<Result<Vec<i64>, _>>().map_err(storage)
    }

    fn finished_turns(&self, ids: &[i64]) -> Result<Vec<TurnData>, AppError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().map_err(storage)?;
        let marks = vec!["?"; ids.len()].join(",");
        let sql = format!("{FINISHED} AND t.id IN ({marks}) ORDER BY t.id");
        let mut stmt = conn.prepare(&sql).map_err(storage)?; // no-mut: query_map needs &mut Statement
        let rows = stmt
            .query_map(params_from_iter(ids), |r| {
                Ok(TurnData {
                    id: r.get(0)?,
                    task: r.get(1)?,
                    title: r.get(2)?,
                    prompt: r.get(3)?,
                    reply: r.get(4)?,
                    started: r.get(5)?,
                    ended: r.get(6)?,
                })
            })
            .map_err(storage)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage)
    }
}

impl SearchStore for SearchDb {
    fn state(&self) -> Result<IndexState, AppError> {
        let conn = self.conn.lock().map_err(storage)?;
        let row = conn.query_row("SELECT row_count, written_at FROM search_state WHERE id = 1", [], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        });
        match row {
            Ok((rows, written_at)) => Ok(IndexState { rows: u64::try_from(rows).unwrap_or(0), written_at }),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(IndexState::default()),
            Err(e) => Err(storage(e)),
        }
    }

    fn known_files(&self) -> Result<Vec<(String, i64)>, AppError> {
        let conn = self.conn.lock().map_err(storage)?;
        let mut stmt = conn.prepare("SELECT path, modified_ns FROM search_files").map_err(storage)?; // no-mut: query_map needs &mut Statement
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(storage)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage)
    }

    fn known_turns(&self) -> Result<Vec<i64>, AppError> {
        let conn = self.conn.lock().map_err(storage)?;
        let mut stmt = conn.prepare("SELECT turn_id FROM search_turns").map_err(storage)?; // no-mut: query_map needs &mut Statement
        let rows = stmt.query_map([], |r| r.get(0)).map_err(storage)?;
        rows.collect::<Result<Vec<i64>, _>>().map_err(storage)
    }

    fn rebuild(&self, turns: &[TurnData], docs: &[DocRows], now: &str) -> Result<u64, AppError> {
        rebuild(&*self.conn.lock().map_err(storage)?, turns, docs, now).map_err(storage)
    }

    fn apply_delta(&self, d: &Delta, now: &str) -> Result<bool, AppError> {
        delta(&*self.conn.lock().map_err(storage)?, d, now).map_err(storage)
    }

    fn find(&self, expr: &str, rows: usize) -> Result<Vec<Found>, StoreFail> {
        let conn = self.conn.lock().map_err(|_| StoreFail::Storage)?;
        find(&conn, expr, rows)
    }

    fn term_rows(&self, term: &str) -> Result<u64, StoreFail> {
        let conn = self.conn.lock().map_err(|_| StoreFail::Storage)?;
        term_rows(&conn, term)
    }
}
