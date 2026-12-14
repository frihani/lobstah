//! The Go prediction tables: read from the scratch copy, then linked to the tasks the import keeps.

use std::collections::BTreeSet;

use lobstah_database::BetImport;
use lobstah_tasks::TaskRecord;
use rusqlite::Connection;
use rusqlite::types::Value;

/// What the import does with the Go predictions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BetsReport {
    pub bets: usize,
    pub forecasts: usize,
    /// Bets whose task is not imported. They keep their data and lose the task link.
    pub unlinked: usize,
    /// Forecasts whose bet is not in the Go file. They cannot be stored, so they are left out.
    pub orphans: usize,
    /// Bets with no forecast in the Go file (an older schema). Each gets one from its confidence and opened time.
    pub backfilled: usize,
}

impl BetsReport {
    /// Output lines. None when the source holds no prediction.
    pub fn lines(&self) -> Vec<String> {
        let found = [
            (self.bets, format!("bets imported: {}", self.bets)),
            (self.forecasts, format!("bet forecasts imported: {}", self.forecasts)),
            (self.unlinked, format!("bets with the task link cleared (task not imported): {}", self.unlinked)),
            (self.orphans, format!("bet forecasts skipped (no such bet): {}", self.orphans)),
            (self.backfilled, format!("bet forecasts backfilled (none in the Go file): {}", self.backfilled)),
        ];
        found.into_iter().filter(|(n, _)| *n > 0).map(|(_, line)| line).collect()
    }
}

fn columns(conn: &Connection, table: &str) -> rusqlite::Result<BTreeSet<String>> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?; // no-mut: query_map needs &mut Statement
    stmt.query_map([table], |r| r.get(0))?.collect()
}

fn rows(conn: &Connection, sql: &str, width: usize) -> rusqlite::Result<Vec<Vec<Value>>> {
    let mut stmt = conn.prepare(sql)?; // no-mut: query_map needs &mut Statement
    stmt.query_map([], |r| (0..width).map(|i| r.get::<_, Value>(i)).collect::<rusqlite::Result<Vec<_>>>())?.collect()
}

/// Reads the Go `bets` and `bet_forecasts` tables. A missing table gives no rows. A column that older Go files lack reads as empty.
///
/// # Errors
///
/// Fails when a table that exists cannot be read.
pub fn read(conn: &Connection) -> rusqlite::Result<BetImport> {
    let have = columns(conn, "bets")?;
    if have.is_empty() {
        return Ok(BetImport::default());
    }
    let pick = |name: &str, fallback: &str| if have.contains(name) { name.to_owned() } else { fallback.to_owned() };
    let sql = format!(
        "SELECT id, claim, domain, confidence, task_id, opened_at, due_at, resolved_at, outcome, note, {}, {} \
         FROM bets ORDER BY opened_at, id",
        pick("withdrawn_at", "NULL"),
        pick("resolves", "''")
    );
    let bets = rows(conn, &sql, 12)?;
    let forecasts = if columns(conn, "bet_forecasts")?.is_empty() {
        Vec::new()
    } else {
        rows(conn, "SELECT bet_id, confidence, stated_at, COALESCE(reason, '') FROM bet_forecasts ORDER BY id", 4)?
    };
    Ok(BetImport { bets, forecasts })
}

/// Clears the task link of a bet whose task is not imported, and drops forecasts that have no bet.
pub fn link(found: &BetImport, tasks: &[TaskRecord]) -> (BetImport, BetsReport) {
    let known: BTreeSet<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    let mut bets = found.bets.clone(); // no-mut: the task link is cleared in place
    // no-mut: counts the links cleared in the loop
    let mut unlinked = 0;
    for row in &mut bets {
        if let Some(link @ Value::Text(_)) = row.get_mut(4)
            && !matches!(link, Value::Text(id) if known.contains(id.as_str()))
        {
            *link = Value::Null;
            unlinked += 1;
        }
    }
    let ids: BTreeSet<&str> = bets
        .iter()
        .filter_map(|r| if let Some(Value::Text(id)) = r.first() { Some(id.as_str()) } else { None })
        .collect();
    let has_bet = |r: &&Vec<Value>| matches!(r.first(), Some(Value::Text(id)) if ids.contains(id.as_str()));
    let mut forecasts: Vec<Vec<Value>> = found.forecasts.iter().filter(has_bet).cloned().collect(); // no-mut: backfill appends
    let seen: BTreeSet<&str> = found
        .forecasts
        .iter()
        .filter_map(|r| if let Some(Value::Text(id)) = r.first() { Some(id.as_str()) } else { None })
        .collect();
    let backfill: Vec<Vec<Value>> = bets
        .iter()
        .filter(|r| matches!(r.first(), Some(Value::Text(id)) if !seen.contains(id.as_str())))
        .filter_map(|r| {
            Some(vec![r.first()?.clone(), r.get(3)?.clone(), r.get(5)?.clone(), Value::Text(String::new())])
        })
        .collect();
    let backfilled = backfill.len();
    let kept = forecasts.len();
    forecasts.extend(backfill);
    let report = BetsReport {
        bets: bets.len(),
        forecasts: forecasts.len(),
        unlinked,
        orphans: found.forecasts.len() - kept,
        backfilled,
    };
    (BetImport { bets, forecasts }, report)
}
