//! The stored input queue and the injection markers (SPEC 22, 23, 39). Rows and the store port.
//!
//! The marker holds the normalized text itself, not a hash: the workspace has no SHA-256 crate.
//! The match is exact. No text ever reaches a log, a `Debug` print or an error.

use crate::errors::AppError;
use lobstah_core::ids::TaskId;
use std::fmt;
use std::sync::Mutex;

/// One pending input, oldest first by `id`.
#[derive(Clone, PartialEq, Eq)]
pub struct QueuedInput {
    pub id: i64,
    pub text: String,
    pub source: String,
}

impl fmt::Debug for QueuedInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueuedInput").field("id", &self.id).field("bytes", &self.text.len()).finish_non_exhaustive()
    }
}

/// One injection marker.
#[derive(Clone, PartialEq, Eq)]
pub struct MarkerRow {
    pub id: i64,
    /// The normalized text that was pasted.
    pub text: String,
    pub source: String,
    pub created_at: String,
}

impl fmt::Debug for MarkerRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkerRow").field("id", &self.id).field("source", &self.source).finish_non_exhaustive()
    }
}

/// Queue and marker storage. Every call is one statement or one transaction.
pub trait InputStore: Send + Sync {
    /// Appends a pending input unless the task already holds `max`. Returns `None` when full, else the new id and
    /// the pending count.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn queue_input(
        &self,
        task: &TaskId,
        text: &str,
        source: &str,
        now: &str,
        max: usize,
    ) -> Result<Option<(i64, usize)>, AppError>;

    /// The oldest pending input of the task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn next_input(&self, task: &TaskId) -> Result<Option<QueuedInput>, AppError>;

    /// Claims one input: writes it `DELIVERED` only if it is still `QUEUED`, and keeps only the newest few
    /// delivered rows of the task. Returns whether this call changed the row.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn claim_input(&self, task: &TaskId, id: i64, now: &str) -> Result<bool, AppError>;

    /// Undoes a claim: writes the input `QUEUED` only if it is still `DELIVERED`. Returns whether it changed the row.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn requeue_input(&self, task: &TaskId, id: i64) -> Result<bool, AppError>;

    /// How many inputs of the task wait.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn pending_inputs(&self, task: &TaskId) -> Result<usize, AppError>;

    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn add_marker(&self, task: &TaskId, text: &str, source: &str, now: &str) -> Result<(), AppError>;

    /// The markers of the task, oldest first.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn markers(&self, task: &TaskId) -> Result<Vec<MarkerRow>, AppError>;

    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn remove_marker(&self, id: i64) -> Result<(), AppError>;
}

/// Delivered rows kept per task.
pub const DELIVERED_KEPT: usize = 20;

#[derive(Clone)]
struct Row {
    task: TaskId,
    input: QueuedInput,
    delivered: bool,
}

#[derive(Default)]
struct Inner {
    rows: Vec<Row>,
    markers: Vec<(TaskId, MarkerRow)>,
    next: i64,
}

/// Queue and markers in memory, for the stores used in tests. It follows the SQL rules.
#[derive(Default)]
pub struct MemoryInputs(Mutex<Inner>);

impl MemoryInputs {
    /// Drops everything the task owns, as a cascade does.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the lock is poisoned.
    pub fn remove_task(&self, id: &TaskId) -> Result<(), AppError> {
        let mut g = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: retain edits in place
        g.rows.retain(|r| r.task != *id);
        g.markers.retain(|(t, _)| t != id);
        Ok(())
    }
}

impl InputStore for MemoryInputs {
    fn queue_input(
        &self,
        task: &TaskId,
        text: &str,
        source: &str,
        _now: &str,
        max: usize,
    ) -> Result<Option<(i64, usize)>, AppError> {
        let mut g = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: pushes rows
        let pending = g.rows.iter().filter(|r| r.task == *task && !r.delivered).count();
        if pending >= max {
            return Ok(None);
        }
        g.next += 1;
        let id = g.next;
        let input = QueuedInput { id, text: text.to_owned(), source: source.to_owned() };
        g.rows.push(Row { task: task.clone(), input, delivered: false });
        Ok(Some((id, pending + 1)))
    }

    fn next_input(&self, task: &TaskId) -> Result<Option<QueuedInput>, AppError> {
        let g = self.0.lock().map_err(|_| AppError::Storage)?;
        Ok(g.rows.iter().find(|r| r.task == *task && !r.delivered).map(|r| r.input.clone()))
    }

    fn claim_input(&self, task: &TaskId, id: i64, _now: &str) -> Result<bool, AppError> {
        let mut g = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edits rows
        let mut changed = false; // no-mut: set in the loop
        for r in g.rows.iter_mut().filter(|r| r.task == *task && r.input.id == id && !r.delivered) {
            r.delivered = true;
            changed = true;
        }
        let done: Vec<i64> = g.rows.iter().filter(|r| r.task == *task && r.delivered).map(|r| r.input.id).collect();
        let cut = done.len().saturating_sub(DELIVERED_KEPT);
        let old: Vec<i64> = done.into_iter().take(cut).collect();
        g.rows.retain(|r| !old.contains(&r.input.id));
        Ok(changed)
    }

    fn requeue_input(&self, task: &TaskId, id: i64) -> Result<bool, AppError> {
        let mut g = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edits rows
        let mut changed = false; // no-mut: set in the loop
        for r in g.rows.iter_mut().filter(|r| r.task == *task && r.input.id == id && r.delivered) {
            r.delivered = false;
            changed = true;
        }
        Ok(changed)
    }

    fn pending_inputs(&self, task: &TaskId) -> Result<usize, AppError> {
        let g = self.0.lock().map_err(|_| AppError::Storage)?;
        Ok(g.rows.iter().filter(|r| r.task == *task && !r.delivered).count())
    }

    fn add_marker(&self, task: &TaskId, text: &str, source: &str, now: &str) -> Result<(), AppError> {
        let mut g = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: pushes rows
        g.next += 1;
        let row =
            MarkerRow { id: g.next, text: text.to_owned(), source: source.to_owned(), created_at: now.to_owned() };
        g.markers.push((task.clone(), row));
        Ok(())
    }

    fn markers(&self, task: &TaskId) -> Result<Vec<MarkerRow>, AppError> {
        let g = self.0.lock().map_err(|_| AppError::Storage)?;
        Ok(g.markers.iter().filter(|(t, _)| t == task).map(|(_, m)| m.clone()).collect())
    }

    fn remove_marker(&self, id: i64) -> Result<(), AppError> {
        self.0.lock().map_err(|_| AppError::Storage)?.markers.retain(|(_, m)| m.id != id);
        Ok(())
    }
}
