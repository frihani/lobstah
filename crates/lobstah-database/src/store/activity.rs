//! The activity part of the in-memory store.

use super::MemoryStore;
use lobstah_core::ids::TaskId;
use lobstah_tasks::{ActivityStore, AppError};

impl ActivityStore for MemoryStore {
    fn touch_activity(&self, id: &TaskId, at: &str) -> Result<(), AppError> {
        self.activity.touch_activity(id, at)
    }

    fn last_activity(&self, id: &TaskId) -> Result<String, AppError> {
        self.activity.last_activity(id)
    }
}
