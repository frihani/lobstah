//! The session title Claude reports at a later `SessionStart`. It is kept, then applied at Done or Archived.
//!
//! It is never applied at `SessionStart`, so an explicit rename always wins.

use crate::hook_event::HookEvent;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::{derive, naming};

/// The title a task has until the owner or the first prompt changes it.
fn default_title(task: &TaskRecord, first_prompt: &str) -> String {
    if let Some(title) = derive::derive_title(first_prompt) {
        return title;
    }
    let part = task.cwd.rsplit('/').find(|part| !part.is_empty()).unwrap_or("");
    let cleaned = naming::clean_title(part);
    if cleaned.is_empty() { naming::untitled(task.short_id.as_str()) } else { cleaned }
}

impl Tasks {
    fn warn(&self, task: &TaskRecord, what: &str) {
        if let Some(log) = self.folders.as_ref().and_then(|p| p.log.as_ref()) {
            log(&format!("task {}: {what}", task.short_id.as_str()));
        }
    }

    /// At `SessionStart` from `compact`, `resume` or `fork`: keeps a new session title. A failure only logs.
    pub(crate) fn cache_session_title(&self, task: &TaskRecord, event: &HookEvent) {
        let title = event.session_title.as_deref().unwrap_or_default();
        let source = event.source.as_deref().unwrap_or_default();
        if !matches!(source, "compact" | "resume" | "fork") || title.is_empty() || title == task.title {
            return;
        }
        if self.store.set_pending_title(&task.id, title).is_err() {
            self.warn(task, "could not cache the session title");
        }
    }

    /// At Done or Archived: the kept title becomes the title only while the title is the untouched default.
    /// The kept title is cleared either way. The caller holds the lock.
    pub(crate) fn apply_pending_title(&self, task: TaskRecord) -> TaskRecord {
        let Ok(Some(pending)) = self.store.pending_title(&task.id) else { return task };
        if self.store.set_pending_title(&task.id, "").is_err() {
            self.warn(&task, "could not clear the cached session title");
        }
        let first_prompt = self.store.first_prompt(&task.id).unwrap_or_default();
        if task.title != default_title(&task, &first_prompt) {
            return task;
        }
        self.retitle_locked(&task, &pending).unwrap_or_else(|_| {
            self.warn(&task, "could not apply the cached session title");
            task.clone()
        })
    }
}
