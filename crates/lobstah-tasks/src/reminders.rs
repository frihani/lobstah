//! Reminders, part 1 (SPEC 68.2 to 68.4, 68.11, 68.12): create, list and cancel. Nothing fires and nothing is delivered.
//!
//! Lock order: the one `changing` lock, then the store's own lock. Create and cancel take `changing`. List does not.
//! No prompt text ever reaches a log or a `Debug` print.

use crate::errors::AppError;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use crate::turns::TURN_TEXT_MAX;
use lobstah_core::ids::{ReminderId, TaskId};
use lobstah_core::{derive, recur, reminder, search};
use std::fmt;
use std::sync::Mutex;

/// The instant `0001-01-01T00:00:00Z`, which stands for "no time".
const ZERO_SECS: i64 = -62_135_596_800;

/// One stored reminder. Empty text means unset, as in the table.
#[derive(Clone, PartialEq, Eq)]
pub struct ReminderRow {
    pub id: String,
    pub task_id: TaskId,
    /// The wrapped text, as stored and delivered.
    pub prompt: String,
    pub created_at: String,
    pub due_at: String,
    pub fired_at: String,
    pub fired_via: String,
    pub cancelled_at: String,
    pub recur: String,
    pub keep_open: bool,
    pub stuck_notified_at: String,
}

impl fmt::Debug for ReminderRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReminderRow").field("short_id", &reminder::short_id(&self.id)).finish_non_exhaustive()
    }
}

/// A reminder with the task facts the view shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReminderItem {
    pub row: ReminderRow,
    pub task_title: String,
    pub task_short_id: String,
}

/// Why a reminder call failed. The text is safe to show. It may echo the id the caller typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReminderError {
    /// A user mistake. Wire code `INVALID_REQUEST`.
    Invalid(String),
    /// No reminder matches. Wire code `NOT_FOUND`.
    NotFound(String),
    /// The reminder fired or was cancelled. Wire code `ALREADY_RESOLVED`.
    Resolved(String),
    /// The task lookup or the store failed.
    Task(AppError),
}

impl fmt::Display for ReminderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(m) | Self::NotFound(m) | Self::Resolved(m) => f.write_str(m),
            Self::Task(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReminderError {}

impl From<AppError> for ReminderError {
    fn from(e: AppError) -> Self {
        Self::Task(e)
    }
}

/// The port for reminder storage. A deleted task takes its reminders along.
pub trait ReminderStore: Send + Sync {
    /// Adds a reminder. The task must exist.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn insert_reminder(&self, row: &ReminderRow) -> Result<(), AppError>;

    /// Pending reminders, then fired ones when `all`. Cancelled ones never. Earliest `due_at` first inside each group.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn list_reminders(&self, all: bool) -> Result<Vec<ReminderRow>, AppError>;

    /// Every reminder in any state whose full id or short id is `id`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn find_reminders(&self, id: &str) -> Result<Vec<ReminderRow>, AppError>;

    /// Sets `cancelled_at` when the reminder is still pending. False when it is not.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn cancel_reminder(&self, id: &str, now: &str) -> Result<bool, AppError>;

    /// Pending reminders with `due_at` at or before `now`, oldest first, at most `limit`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn due_reminders(&self, now: &str, limit: usize) -> Result<Vec<ReminderRow>, AppError>;

    /// Sets `fired_at` and `fired_via` only if the reminder is still pending. Returns whether this call changed the row.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn mark_fired(&self, id: &str, via: &str, now: &str) -> Result<bool, AppError>;

    /// Writes the `stop_when_idle` flag of the task (SPEC 68.9).
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn set_stop_when_idle(&self, task: &TaskId, on: bool) -> Result<(), AppError>;

    /// Reads the `stop_when_idle` flag of the task. A task with no flag reads false.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn stop_when_idle(&self, task: &TaskId) -> Result<bool, AppError>;
}

/// Reminder rows in memory, for the stores used in tests. It follows the SQL rules of the real store.
#[derive(Default)]
pub struct MemoryReminders(Mutex<Vec<ReminderRow>>, Mutex<Vec<TaskId>>);

impl MemoryReminders {
    /// Drops every reminder of the task, as the foreign key does in SQL.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the lock is poisoned.
    pub fn remove_task(&self, id: &TaskId) -> Result<(), AppError> {
        self.0.lock().map_err(|_| AppError::Storage)?.retain(|r| r.task_id != *id);
        Ok(())
    }
}

impl ReminderStore for MemoryReminders {
    fn insert_reminder(&self, row: &ReminderRow) -> Result<(), AppError> {
        self.0.lock().map_err(|_| AppError::Storage)?.push(row.clone());
        Ok(())
    }

    fn list_reminders(&self, all: bool) -> Result<Vec<ReminderRow>, AppError> {
        let key = |r: &ReminderRow| (!r.fired_at.is_empty(), r.due_at.clone(), r.created_at.clone(), r.id.clone());
        let guard = self.0.lock().map_err(|_| AppError::Storage)?;
        let mut rows: Vec<ReminderRow> = // no-mut: sorted below
            guard.iter().filter(|r| r.cancelled_at.is_empty() && (all || r.fired_at.is_empty())).cloned().collect();
        rows.sort_by_key(key);
        Ok(rows)
    }

    fn find_reminders(&self, id: &str) -> Result<Vec<ReminderRow>, AppError> {
        let all = self.0.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().filter(|r| r.id == id || reminder::short_id(&r.id) == id).cloned().collect())
    }

    fn cancel_reminder(&self, id: &str, now: &str) -> Result<bool, AppError> {
        let mut all = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let pending = all.iter_mut().find(|r| r.id == id && r.fired_at.is_empty() && r.cancelled_at.is_empty());
        Ok(pending.map(|r| now.clone_into(&mut r.cancelled_at)).is_some())
    }

    fn due_reminders(&self, now: &str, limit: usize) -> Result<Vec<ReminderRow>, AppError> {
        let mut rows = self.list_reminders(false)?; // no-mut: cut below
        rows.retain(|r| r.due_at.as_str() <= now);
        rows.truncate(limit);
        Ok(rows)
    }

    fn mark_fired(&self, id: &str, via: &str, now: &str) -> Result<bool, AppError> {
        let mut all = self.0.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let pending = all.iter_mut().find(|r| r.id == id && r.fired_at.is_empty() && r.cancelled_at.is_empty());
        Ok(pending
            .map(|r| {
                now.clone_into(&mut r.fired_at);
                via.clone_into(&mut r.fired_via);
            })
            .is_some())
    }

    fn set_stop_when_idle(&self, task: &TaskId, on: bool) -> Result<(), AppError> {
        let mut flags = self.1.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        flags.retain(|t| t != task);
        if on {
            flags.push(task.clone());
        }
        Ok(())
    }

    fn stop_when_idle(&self, task: &TaskId) -> Result<bool, AppError> {
        Ok(self.1.lock().map_err(|_| AppError::Storage)?.contains(task))
    }
}

/// What `reminder.create` takes.
pub struct NewReminder<'a> {
    pub selector: &'a str,
    pub prompt: &'a str,
    pub due_at: &'a str,
    pub recur: &'a str,
    pub keep_open: bool,
}

fn invalid(text: &str) -> ReminderError {
    ReminderError::Invalid(text.to_owned())
}

/// The due time as canonical `YYYY-MM-DDTHH:MM:SSZ`. Empty text and the zero time are refused.
fn due_text(due_at: &str) -> Result<String, ReminderError> {
    match search::epoch_secs(due_at.trim()) {
        _ if due_at.trim().is_empty() => Err(invalid("due_at is required")),
        Some(ZERO_SECS) => Err(invalid("due_at is required")),
        Some(secs) => Ok(search::rfc3339(secs)),
        None => Err(invalid("due_at is not a time")),
    }
}

impl Tasks {
    /// Creates a pending reminder for the task. The check order is the spec's: prompt, due time, selector, rule, task.
    /// A due time in the past is accepted. Any lifecycle is accepted: firing reopens a done task (SPEC 68.8).
    ///
    /// # Errors
    ///
    /// Fails with [`ReminderError::Invalid`] for a blank prompt, a bad time, a blank selector or a bad rule,
    /// and with the task lookup or store error otherwise.
    pub fn create_reminder(&self, new: &NewReminder<'_>) -> Result<ReminderItem, ReminderError> {
        if new.prompt.trim().is_empty() {
            return Err(invalid("the prompt is empty"));
        }
        let due_at = due_text(new.due_at)?;
        if new.selector.trim().is_empty() {
            return Err(invalid("the task selector is empty"));
        }
        let recur = new.recur.trim();
        if !recur.is_empty() {
            recur::parse(recur).map_err(ReminderError::Invalid)?;
        }
        let _changing = self.guard()?;
        let task = self.get_task(new.selector)?;
        let row = ReminderRow {
            id: ReminderId::from_bytes(self.ids.uuid_bytes()).to_string(),
            task_id: task.id.clone(),
            prompt: derive::bounded(&reminder::wrap(new.prompt), TURN_TEXT_MAX).to_owned(),
            created_at: self.clock.now(),
            due_at,
            fired_at: String::new(),
            fired_via: String::new(),
            cancelled_at: String::new(),
            recur: recur.to_owned(),
            keep_open: new.keep_open,
            stuck_notified_at: String::new(),
        };
        self.store.insert_reminder(&row)?;
        Ok(item_of(row, Some(&task)))
    }

    /// Lists pending reminders, then fired ones when `all`, each group by earliest due time.
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn list_reminders(&self, all: bool) -> Result<Vec<ReminderItem>, ReminderError> {
        let rows = self.store.list_reminders(all)?;
        let tasks = self.store.list()?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let task = tasks.iter().find(|t| t.id == r.task_id);
                item_of(r, task)
            })
            .collect())
    }

    /// Cancels a pending reminder by full id or short id. The row stays stored.
    ///
    /// # Errors
    ///
    /// Fails with [`ReminderError::Invalid`] for a blank or ambiguous id, [`ReminderError::NotFound`] for no match,
    /// and [`ReminderError::Resolved`] for a fired or cancelled reminder.
    pub fn cancel_reminder(&self, id: &str) -> Result<(), ReminderError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(invalid("the reminder id is empty"));
        }
        let _changing = self.guard()?;
        let found = self.store.find_reminders(id)?;
        let [one] = found.as_slice() else {
            return Err(if found.is_empty() {
                ReminderError::NotFound(format!("reminder not found: {id}"))
            } else {
                let list: Vec<&str> = found.iter().map(|r| r.id.as_str()).collect();
                ReminderError::Invalid(format!(
                    "reminder id {id} matches {} reminders: {}",
                    list.len(),
                    list.join(", ")
                ))
            });
        };
        if !one.fired_at.is_empty() {
            return Err(ReminderError::Resolved(format!("reminder already fired: {}", one.id)));
        }
        if !one.cancelled_at.is_empty() || !self.store.cancel_reminder(&one.id, &self.clock.now())? {
            return Err(ReminderError::Resolved(format!("reminder already cancelled: {}", one.id)));
        }
        Ok(())
    }
}

fn item_of(row: ReminderRow, task: Option<&TaskRecord>) -> ReminderItem {
    let task_title = task.map(|t| t.title.clone()).unwrap_or_default();
    let task_short_id = task.map(|t| t.short_id.to_string()).unwrap_or_default();
    ReminderItem { row, task_title, task_short_id }
}
