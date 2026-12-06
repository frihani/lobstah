//! The turn record: the prompt and the reply of each turn, kept for later search.
//!
//! Every write goes through [`Tasks::close_turn_record`] or [`Tasks::open_turn_record`]. A failed write is
//! logged by short id and never fails the caller. No text ever reaches a log or an error.

use crate::errors::AppError;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::derive;
use lobstah_core::ids::TaskId;
use lobstah_core::state::Turn;
use std::fmt;
use std::sync::Mutex;

/// Most bytes of a prompt or a reply the record keeps, cut on a character boundary.
pub const TURN_TEXT_MAX: usize = 65536;

/// Where a turn stands. The names are the spec's (section 72.3 and the Go original).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnState {
    InProgress,
    /// The turn ended with a reply.
    Completed,
    /// The turn was cut off: esc, stop, a new prompt, a lost session or a finished task.
    Interrupted,
}

impl TurnState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "IN_PROGRESS",
            Self::Completed => "COMPLETED",
            Self::Interrupted => "INTERRUPTED",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        [Self::InProgress, Self::Completed, Self::Interrupted].into_iter().find(|s| s.as_str() == text)
    }
}

/// One stored turn. `ended_at` is `None` while the turn is in progress.
#[derive(Clone, PartialEq, Eq)]
pub struct TurnRow {
    pub id: i64,
    pub state: TurnState,
    pub prompt: String,
    pub reply: String,
    pub started_at: String,
    pub ended_at: Option<String>,
}

/// The text fields show only their size, so a log or a failed assertion never holds a prompt or a reply.
impl fmt::Debug for TurnRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TurnRow")
            .field("id", &self.id)
            .field("state", &self.state)
            .field("prompt_bytes", &self.prompt.len())
            .field("reply_bytes", &self.reply.len())
            .finish_non_exhaustive()
    }
}

/// True while Claude still works on the turn or waits for an answer inside it.
#[must_use]
pub fn in_flight(turn: Turn) -> bool {
    matches!(turn, Turn::Working | Turn::Question | Turn::Permission)
}

/// Turn rows in memory, for the stores used in tests. It follows the SQL rules of the real store.
#[derive(Default)]
pub struct MemoryTurns(Mutex<Vec<(TaskId, TurnRow)>>);

impl MemoryTurns {
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the lock is poisoned.
    pub fn open(&self, id: &TaskId, prompt: &str, now: &str) -> Result<(), AppError> {
        let mut all = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        for (_, row) in all.iter_mut().filter(|(t, r)| t == id && r.state == TurnState::InProgress) {
            row.state = TurnState::Interrupted;
            row.ended_at = Some(now.to_owned());
        }
        let next = all.iter().map(|(_, r)| r.id).max().unwrap_or(0) + 1;
        let row = TurnRow {
            id: next,
            state: TurnState::InProgress,
            prompt: prompt.to_owned(),
            reply: String::new(),
            started_at: now.to_owned(),
            ended_at: None,
        };
        all.push((id.clone(), row));
        Ok(())
    }

    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the lock is poisoned.
    pub fn close(&self, id: &TaskId, reply: Option<&str>, now: &str) -> Result<bool, AppError> {
        let mut all = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let open = all.iter_mut().find(|(t, r)| t == id && r.state == TurnState::InProgress);
        let Some((_, row)) = open else { return Ok(false) };
        row.state = if reply.is_some() { TurnState::Completed } else { TurnState::Interrupted };
        row.reply = reply.unwrap_or_default().to_owned();
        row.ended_at = Some(now.to_owned());
        Ok(true)
    }

    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the lock is poisoned.
    pub fn count_finished(&self, id: &TaskId) -> Result<usize, AppError> {
        Ok(self.list(id)?.iter().filter(|r| r.state != TurnState::InProgress).count())
    }

    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the lock is poisoned.
    pub fn list(&self, id: &TaskId) -> Result<Vec<TurnRow>, AppError> {
        let all = self.0.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().filter(|(t, _)| t == id).map(|(_, r)| r.clone()).collect())
    }

    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the lock is poisoned.
    pub fn remove(&self, id: &TaskId) -> Result<(), AppError> {
        self.0.lock().map_err(|_| AppError::Storage)?.retain(|(t, _)| t != id);
        Ok(())
    }
}

/// The text as received, cut to the size limit on a character boundary.
fn stored(text: &str) -> String {
    derive::bounded(text, TURN_TEXT_MAX).to_owned()
}

impl Tasks {
    /// Opens a turn with the prompt. A turn still in progress is closed as cut off first.
    pub(crate) fn open_turn_record(&self, task: &TaskRecord, prompt: &str, now: &str) {
        if self.store.open_turn(&task.id, &stored(prompt), now).is_err() {
            self.turn_write_failed(task);
        }
    }

    /// The one place that closes a turn. A reply finishes it. No reply means it was cut off.
    /// It does nothing when the task has no turn in progress.
    pub(crate) fn close_turn_record(&self, task: &TaskRecord, reply: Option<&str>, now: &str) {
        let reply = reply.map(stored);
        if self.store.close_turn(&task.id, reply.as_deref(), now).is_err() {
            self.turn_write_failed(task);
        }
    }

    fn turn_write_failed(&self, task: &TaskRecord) {
        if let Some(log) = self.folders.as_ref().and_then(|p| p.log.as_ref()) {
            log(&format!("lobstah: turn: write failed for task {}", task.short_id));
        }
    }

    /// How many turns of the task ended, finished or cut off.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn finished_turns(&self, id: &TaskId) -> Result<usize, AppError> {
        self.store.count_finished_turns(id)
    }
}
