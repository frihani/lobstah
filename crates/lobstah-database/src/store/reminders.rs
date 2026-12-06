//! The reminder part of the in-memory store.

use super::MemoryStore;
use lobstah_core::ids::TaskId;
use lobstah_tasks::{AppError, ReminderRow, ReminderStore};

impl ReminderStore for MemoryStore {
    fn due_reminders(&self, now: &str, limit: usize) -> Result<Vec<ReminderRow>, AppError> {
        self.reminders.due_reminders(now, limit)
    }

    fn mark_fired(&self, id: &str, via: &str, now: &str) -> Result<bool, AppError> {
        self.reminders.mark_fired(id, via, now)
    }

    fn set_stop_when_idle(&self, task: &TaskId, on: bool) -> Result<(), AppError> {
        self.reminders.set_stop_when_idle(task, on)
    }

    fn stop_when_idle(&self, task: &TaskId) -> Result<bool, AppError> {
        self.reminders.stop_when_idle(task)
    }

    fn insert_reminder(&self, row: &ReminderRow) -> Result<(), AppError> {
        if !self.tasks.lock().map_err(|_| AppError::Storage)?.iter().any(|t| t.id == row.task_id) {
            return Err(AppError::Storage);
        }
        self.reminders.insert_reminder(row)
    }

    fn list_reminders(&self, all: bool) -> Result<Vec<ReminderRow>, AppError> {
        self.reminders.list_reminders(all)
    }

    fn find_reminders(&self, id: &str) -> Result<Vec<ReminderRow>, AppError> {
        self.reminders.find_reminders(id)
    }

    fn cancel_reminder(&self, id: &str, now: &str) -> Result<bool, AppError> {
        self.reminders.cancel_reminder(id, now)
    }
}
