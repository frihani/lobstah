//! The prediction part of the in-memory store.

use super::MemoryStore;
use lobstah_tasks::{AppError, BetRow, BetStore, Change, ForecastRow};

impl BetStore for MemoryStore {
    fn insert_bet(&self, bet: &BetRow) -> Result<(), AppError> {
        let known = |id: &str| self.tasks.lock().map(|t| t.iter().any(|t| t.id.as_str() == id)).unwrap_or(false);
        if !bet.task_id.is_empty() && !known(&bet.task_id) {
            return Err(AppError::Storage);
        }
        self.bets.insert_bet(bet)
    }

    fn get_bet(&self, id: &str) -> Result<Option<BetRow>, AppError> {
        self.bets.get_bet(id)
    }

    fn list_bets(&self, all: bool) -> Result<Vec<BetRow>, AppError> {
        self.bets.list_bets(all)
    }

    fn bet_forecasts(&self, id: &str) -> Result<Vec<ForecastRow>, AppError> {
        self.bets.bet_forecasts(id)
    }

    fn settle_bet(&self, id: &str, held: bool, note: &str, now: &str) -> Result<Change, AppError> {
        self.bets.settle_bet(id, held, note, now)
    }

    fn withdraw_bet(&self, id: &str, reason: &str, now: &str) -> Result<Change, AppError> {
        self.bets.withdraw_bet(id, reason, now)
    }

    fn add_forecast(&self, id: &str, confidence: f64, reason: &str, now: &str) -> Result<Change, AppError> {
        self.bets.add_forecast(id, confidence, reason, now)
    }
}
