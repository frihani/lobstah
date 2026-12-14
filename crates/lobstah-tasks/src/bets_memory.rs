//! Bets in memory, for the stores used in tests. They follow the SQL rules of the real store.

use crate::bets::{BetRow, BetStore, Change, ForecastRow};
use crate::errors::AppError;
use std::sync::Mutex;

#[derive(Default)]
struct Rows {
    bets: Vec<BetRow>,
    forecasts: Vec<(String, ForecastRow)>,
}

/// Bets and forecasts held in memory.
#[derive(Default)]
pub struct MemoryBets(Mutex<Rows>);

impl MemoryBets {
    /// Clears the task of every bet that named it, as the delete of a task does.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the lock is poisoned.
    pub fn forget_task(&self, task: &str) -> Result<(), AppError> {
        let mut rows = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        rows.bets.iter_mut().filter(|b| b.task_id == task).for_each(|b| b.task_id.clear());
        Ok(())
    }
}

fn state(bet: &BetRow) -> Change {
    if !bet.resolved_at.is_empty() {
        Change::Settled
    } else if !bet.withdrawn_at.is_empty() {
        Change::Withdrawn
    } else {
        Change::Done
    }
}

impl BetStore for MemoryBets {
    fn insert_bet(&self, bet: &BetRow) -> Result<(), AppError> {
        let mut rows = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        if rows.bets.iter().any(|b| b.id == bet.id) {
            return Err(AppError::Storage);
        }
        rows.bets.push(bet.clone());
        let opening =
            ForecastRow { confidence: bet.confidence, stated_at: bet.opened_at.clone(), reason: String::new() };
        rows.forecasts.push((bet.id.clone(), opening));
        Ok(())
    }

    fn get_bet(&self, id: &str) -> Result<Option<BetRow>, AppError> {
        Ok(self.0.lock().map_err(|_| AppError::Storage)?.bets.iter().find(|b| b.id == id).cloned())
    }

    fn list_bets(&self, all: bool) -> Result<Vec<BetRow>, AppError> {
        let rows = self.0.lock().map_err(|_| AppError::Storage)?;
        let mut out: Vec<BetRow> = // no-mut: sorted below
            rows.bets.iter().filter(|b| b.withdrawn_at.is_empty() && (all || b.resolved_at.is_empty())).cloned().collect();
        out.sort_by(|a, b| (!a.resolved_at.is_empty(), &a.opened_at).cmp(&(!b.resolved_at.is_empty(), &b.opened_at)));
        Ok(out)
    }

    fn bet_forecasts(&self, id: &str) -> Result<Vec<ForecastRow>, AppError> {
        let rows = self.0.lock().map_err(|_| AppError::Storage)?;
        let mut out: Vec<ForecastRow> = // no-mut: sorted below, stable so equal times keep their order
            rows.forecasts.iter().filter(|(b, _)| b == id).map(|(_, f)| f.clone()).collect();
        out.sort_by(|a, b| a.stated_at.cmp(&b.stated_at));
        Ok(out)
    }

    fn settle_bet(&self, id: &str, held: bool, note: &str, now: &str) -> Result<Change, AppError> {
        let mut rows = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let Some(bet) = rows.bets.iter_mut().find(|b| b.id == id) else { return Ok(Change::NoSuch) };
        let found = state(bet);
        if found == Change::Done {
            now.clone_into(&mut bet.resolved_at);
            note.clone_into(&mut bet.note);
            bet.outcome = Some(held);
        }
        Ok(found)
    }

    fn withdraw_bet(&self, id: &str, reason: &str, now: &str) -> Result<Change, AppError> {
        let mut rows = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let Some(bet) = rows.bets.iter_mut().find(|b| b.id == id) else { return Ok(Change::NoSuch) };
        let found = state(bet);
        if found == Change::Done {
            now.clone_into(&mut bet.withdrawn_at);
            reason.clone_into(&mut bet.note);
        }
        Ok(found)
    }

    fn add_forecast(&self, id: &str, confidence: f64, reason: &str, now: &str) -> Result<Change, AppError> {
        let mut rows = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let Some(bet) = rows.bets.iter_mut().find(|b| b.id == id) else { return Ok(Change::NoSuch) };
        let found = state(bet);
        if found == Change::Done {
            bet.confidence = confidence;
            let row = ForecastRow { confidence, stated_at: now.to_owned(), reason: reason.to_owned() };
            rows.forecasts.push((id.to_owned(), row));
        }
        Ok(found)
    }
}
