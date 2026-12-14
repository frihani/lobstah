//! The `bets` and `bet_forecasts` tables (migration 27). Every write is one immediate transaction.

use super::SqliteStore;
use super::write_tx::write_tx;
use lobstah_tasks::{AppError, BetRow, BetStore, Change, ForecastRow};
use rusqlite::{Connection, OptionalExtension, Row, params};

const COLUMNS: &str = "id, claim, domain, confidence, task_id, opened_at, due_at, resolved_at, outcome, note, \
     withdrawn_at, resolves";

fn read(r: &Row<'_>) -> rusqlite::Result<BetRow> {
    let text = |i: usize| r.get::<_, Option<String>>(i).map(Option::unwrap_or_default);
    Ok(BetRow {
        id: r.get(0)?,
        claim: r.get(1)?,
        domain: r.get(2)?,
        confidence: r.get(3)?,
        task_id: text(4)?,
        opened_at: r.get(5)?,
        due_at: text(6)?,
        resolved_at: text(7)?,
        outcome: r.get::<_, Option<i64>>(8)?.map(|n| n == 1),
        note: text(9)?,
        withdrawn_at: text(10)?,
        resolves: r.get(11)?,
    })
}

/// NULL for empty text.
fn nullable(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

/// What a write would find: settled first, then withdrawn, as Go checks them.
fn find(conn: &Connection, id: &str) -> Result<Change, AppError> {
    let row = conn
        .query_row("SELECT resolved_at, withdrawn_at FROM bets WHERE id = ?1", params![id], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .optional()
        .map_err(|_| AppError::Storage)?;
    Ok(match row {
        None => Change::NoSuch,
        Some((Some(_), _)) => Change::Settled,
        Some((None, Some(_))) => Change::Withdrawn,
        Some((None, None)) => Change::Done,
    })
}

fn run(conn: &Connection, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Result<(), AppError> {
    conn.execute(sql, args).map(|_| ()).map_err(|_| AppError::Storage)
}

impl BetStore for SqliteStore {
    fn insert_bet(&self, bet: &BetRow) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = write_tx(&conn)?;
        run(
            &tx,
            &format!("INSERT INTO bets ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, NULL, NULL, NULL, ?8)"),
            params![
                bet.id,
                bet.claim,
                bet.domain,
                bet.confidence,
                nullable(&bet.task_id),
                bet.opened_at,
                nullable(&bet.due_at),
                bet.resolves
            ],
        )?;
        run(
            &tx,
            "INSERT INTO bet_forecasts (bet_id, confidence, stated_at, reason) VALUES (?1, ?2, ?3, '')",
            params![bet.id, bet.confidence, bet.opened_at],
        )?;
        tx.commit().map_err(|_| AppError::Storage)
    }

    fn get_bet(&self, id: &str) -> Result<Option<BetRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.query_row(&format!("SELECT {COLUMNS} FROM bets WHERE id = ?1"), params![id], read)
            .optional()
            .map_err(|_| AppError::Storage)
    }

    fn list_bets(&self, all: bool) -> Result<Vec<BetRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let open = if all { "" } else { " AND resolved_at IS NULL" };
        let sql = format!(
            "SELECT {COLUMNS} FROM bets WHERE withdrawn_at IS NULL{open} \
             ORDER BY resolved_at IS NOT NULL, opened_at, rowid"
        );
        conn.prepare(&sql)
            // no-mut: query_map needs &mut Statement
            .and_then(|mut stmt| stmt.query_map([], read)?.collect::<Result<Vec<_>, _>>())
            .map_err(|_| AppError::Storage)
    }

    fn bet_forecasts(&self, id: &str) -> Result<Vec<ForecastRow>, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        conn.prepare("SELECT confidence, stated_at, reason FROM bet_forecasts WHERE bet_id = ?1 ORDER BY stated_at, id")
            .and_then(|mut stmt| {
                // no-mut: query_map needs &mut Statement
                stmt.query_map(params![id], |r| {
                    Ok(ForecastRow { confidence: r.get(0)?, stated_at: r.get(1)?, reason: r.get(2)? })
                })?
                .collect::<Result<Vec<_>, _>>()
            })
            .map_err(|_| AppError::Storage)
    }

    fn settle_bet(&self, id: &str, held: bool, note: &str, now: &str) -> Result<Change, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = write_tx(&conn)?;
        let found = find(&tx, id)?;
        if found == Change::Done {
            let sql = "UPDATE bets SET resolved_at = ?1, outcome = ?2, note = ?3 WHERE id = ?4";
            run(&tx, sql, params![now, i64::from(held), note, id])?;
            tx.commit().map_err(|_| AppError::Storage)?;
        }
        Ok(found)
    }

    fn withdraw_bet(&self, id: &str, reason: &str, now: &str) -> Result<Change, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = write_tx(&conn)?;
        let found = find(&tx, id)?;
        if found == Change::Done {
            run(&tx, "UPDATE bets SET withdrawn_at = ?1, note = ?2 WHERE id = ?3", params![now, reason, id])?;
            tx.commit().map_err(|_| AppError::Storage)?;
        }
        Ok(found)
    }

    fn add_forecast(&self, id: &str, confidence: f64, reason: &str, now: &str) -> Result<Change, AppError> {
        let conn = self.conn.lock().map_err(|_| AppError::Storage)?;
        let tx = write_tx(&conn)?;
        let found = find(&tx, id)?;
        if found == Change::Done {
            let sql = "INSERT INTO bet_forecasts (bet_id, confidence, stated_at, reason) VALUES (?1, ?2, ?3, ?4)";
            run(&tx, sql, params![id, confidence, now, reason])?;
            run(&tx, "UPDATE bets SET confidence = ?1 WHERE id = ?2", params![confidence, id])?;
            tx.commit().map_err(|_| AppError::Storage)?;
        }
        Ok(found)
    }
}
