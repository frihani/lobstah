//! Predictions (PARITY C5): the rows, the port and the errors. The use cases are in `bets_cases`.
//!
//! No claim, rule, note or reason text ever reaches a log or a `Debug` print.

use crate::errors::AppError;
use std::fmt;

/// One stored prediction. Empty text means unset, as in the other rows.
#[derive(Clone, PartialEq)]
pub struct BetRow {
    pub id: String,
    pub claim: String,
    pub domain: String,
    /// The confidence standing now.
    pub confidence: f64,
    /// The task it was made in. Empty when there was none.
    pub task_id: String,
    pub opened_at: String,
    pub due_at: String,
    pub resolved_at: String,
    /// `None` while open, else whether the claim held.
    pub outcome: Option<bool>,
    pub note: String,
    pub withdrawn_at: String,
    pub resolves: String,
}

impl fmt::Debug for BetRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BetRow").field("id", &self.id).field("domain", &self.domain).finish_non_exhaustive()
    }
}

/// One stated confidence of a bet.
#[derive(Clone, Debug, PartialEq)]
pub struct ForecastRow {
    pub confidence: f64,
    pub stated_at: String,
    pub reason: String,
}

/// What a write to one bet found. Only `Done` changed a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Done,
    NoSuch,
    Settled,
    Withdrawn,
}

/// The port for predictions. A write is one transaction, and it refuses a settled or withdrawn bet.
pub trait BetStore: Send + Sync {
    /// Adds a bet and its opening forecast (the same confidence, at `opened_at`, with no reason).
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn insert_bet(&self, bet: &BetRow) -> Result<(), AppError>;

    /// One bet by full id, withdrawn or not.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn get_bet(&self, id: &str) -> Result<Option<BetRow>, AppError>;

    /// Open bets, then settled ones when `all`. Withdrawn bets never. Oldest first inside each group.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn list_bets(&self, all: bool) -> Result<Vec<BetRow>, AppError>;

    /// The path of one bet, oldest first.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn bet_forecasts(&self, id: &str) -> Result<Vec<ForecastRow>, AppError>;

    /// Sets the outcome and the note of an open bet.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn settle_bet(&self, id: &str, held: bool, note: &str, now: &str) -> Result<Change, AppError>;

    /// Marks an open bet as withdrawn and keeps the reason as its note. It gets no outcome.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn withdraw_bet(&self, id: &str, reason: &str, now: &str) -> Result<Change, AppError>;

    /// Adds a forecast to an open bet and sets the standing confidence, in one transaction.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn add_forecast(&self, id: &str, confidence: f64, reason: &str, now: &str) -> Result<Change, AppError>;
}

/// Why a bet call failed. The text is safe to show. It may echo the id the caller typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BetError {
    /// A user mistake. Wire code `INVALID_REQUEST`.
    Invalid(String),
    /// No bet has this id. Wire code `TASK_NOT_FOUND`, as for reminders.
    NoSuch(String),
    /// The bet is settled or withdrawn. Wire code `ALREADY_RESOLVED`.
    Closed(String),
    /// The store failed.
    Task(AppError),
}

impl fmt::Display for BetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(m) | Self::NoSuch(m) | Self::Closed(m) => f.write_str(m),
            Self::Task(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BetError {}

impl From<AppError> for BetError {
    fn from(e: AppError) -> Self {
        Self::Task(e)
    }
}

/// A bet with its path.
#[derive(Clone, Debug, PartialEq)]
pub struct BetItem {
    pub row: BetRow,
    pub forecasts: Vec<ForecastRow>,
}
