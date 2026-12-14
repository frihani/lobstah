//! The in-memory task store, for tests of the layers above. The daemon uses `SqliteStore`.

use std::sync::Mutex;

use lobstah_core::ids::TaskId;
use lobstah_core::state::{Runtime, Turn};
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{
    AppError, InputStore, MarkerRow, MemoryActivity, MemoryBets, MemoryInputs, MemoryReminders, MemoryTurns,
    QueuedInput, RuntimeInfo, TaskRecord, TaskStore, TurnRow,
};

mod activity;
mod bets;
mod reminders;

/// Keeps tasks in memory. State is lost when the process ends.
#[derive(Default)]
pub struct MemoryStore {
    tasks: Mutex<Vec<TaskRecord>>,
    provisional: Mutex<Vec<TaskId>>,
    paths: Mutex<Vec<(TaskId, String)>>,
    replies: Mutex<Vec<(TaskId, String)>>,
    prompts: Mutex<Vec<(TaskId, String)>>,
    pending: Mutex<Vec<(TaskId, String)>>,
    starred: Mutex<Vec<(TaskId, String)>>,
    adopted: Mutex<Vec<TaskId>>,
    turns: MemoryTurns,
    reminders: MemoryReminders,
    bets: MemoryBets,
    inputs: MemoryInputs,
    activity: MemoryActivity,
}

impl MemoryStore {
    /// Marks the folder of the task as adopted from the Go original, for tests.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    pub fn set_adopted(&self, id: &TaskId) -> Result<(), AppError> {
        self.adopted.lock().map_err(|_| AppError::Storage)?.push(id.clone());
        Ok(())
    }
}

impl InputStore for MemoryStore {
    fn queue_input(
        &self,
        task: &TaskId,
        text: &str,
        source: &str,
        now: &str,
        max: usize,
    ) -> Result<Option<(i64, usize)>, AppError> {
        if !self.tasks.lock().map_err(|_| AppError::Storage)?.iter().any(|t| t.id == *task) {
            return Err(AppError::Storage);
        }
        self.inputs.queue_input(task, text, source, now, max)
    }

    fn next_input(&self, task: &TaskId) -> Result<Option<QueuedInput>, AppError> {
        self.inputs.next_input(task)
    }

    fn claim_input(&self, task: &TaskId, id: i64, now: &str) -> Result<bool, AppError> {
        self.inputs.claim_input(task, id, now)
    }

    fn requeue_input(&self, task: &TaskId, id: i64) -> Result<bool, AppError> {
        self.inputs.requeue_input(task, id)
    }

    fn pending_inputs(&self, task: &TaskId) -> Result<usize, AppError> {
        self.inputs.pending_inputs(task)
    }

    fn add_marker(&self, task: &TaskId, text: &str, source: &str, now: &str) -> Result<(), AppError> {
        self.inputs.add_marker(task, text, source, now)
    }

    fn markers(&self, task: &TaskId) -> Result<Vec<MarkerRow>, AppError> {
        self.inputs.markers(task)
    }

    fn remove_marker(&self, id: i64) -> Result<(), AppError> {
        self.inputs.remove_marker(id)
    }
}

impl TaskStore for MemoryStore {
    fn insert(&self, task: &TaskRecord) -> Result<(), AppError> {
        self.tasks.lock().map_err(|_| AppError::Storage)?.push(task.clone());
        Ok(())
    }

    fn insert_provisional(&self, task: &TaskRecord) -> Result<(), AppError> {
        self.insert(task)?;
        self.mark_provisional(&task.id)
    }

    fn list(&self) -> Result<Vec<TaskRecord>, AppError> {
        Ok(self.tasks.lock().map_err(|_| AppError::Storage)?.clone())
    }

    fn set_title(&self, id: &TaskId, title: &str, updated_at: &str) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        title.clone_into(&mut task.title);
        updated_at.clone_into(&mut task.updated_at);
        self.provisional.lock().map_err(|_| AppError::Storage)?.retain(|p| p != id);
        Ok(())
    }

    fn mark_provisional(&self, id: &TaskId) -> Result<(), AppError> {
        self.provisional.lock().map_err(|_| AppError::Storage)?.push(id.clone());
        Ok(())
    }

    fn promote(&self, id: &TaskId, title: &str, slug: &str, updated_at: &str) -> Result<bool, AppError> {
        let mut marks = self.provisional.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        if !marks.contains(id) {
            return Ok(false);
        }
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        (task.title, task.slug) = (title.to_owned(), slug.to_owned());
        updated_at.clone_into(&mut task.updated_at);
        marks.retain(|p| p != id);
        Ok(true)
    }

    fn set_task_path(&self, id: &TaskId, path: &str) -> Result<(), AppError> {
        if !self.tasks.lock().map_err(|_| AppError::Storage)?.iter().any(|t| t.id == *id) {
            return Err(AppError::NotFound);
        }
        let mut paths = self.paths.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        paths.retain(|(p, _)| p != id);
        paths.push((id.clone(), path.to_owned()));
        Ok(())
    }

    fn is_imported(&self, _id: &TaskId) -> Result<bool, AppError> {
        Ok(false)
    }

    fn is_adopted(&self, id: &TaskId) -> Result<bool, AppError> {
        if !self.tasks.lock().map_err(|_| AppError::Storage)?.iter().any(|t| t.id == *id) {
            return Err(AppError::NotFound);
        }
        Ok(self.adopted.lock().map_err(|_| AppError::Storage)?.contains(id))
    }

    fn task_paths(&self) -> Result<Vec<(TaskId, String)>, AppError> {
        Ok(self.paths.lock().map_err(|_| AppError::Storage)?.iter().filter(|(_, p)| !p.is_empty()).cloned().collect())
    }

    fn set_lifecycle(&self, id: &TaskId, lifecycle: Lifecycle, updated_at: &str) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        task.lifecycle = lifecycle;
        if lifecycle == Lifecycle::Open {
            task.completed_at = None;
        }
        updated_at.clone_into(&mut task.updated_at);
        Ok(())
    }

    fn set_states(&self, id: &TaskId, runtime: Runtime, turn: Turn, updated_at: &str) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        (task.runtime, task.turn) = (runtime, turn);
        updated_at.clone_into(&mut task.updated_at);
        Ok(())
    }

    fn set_ended(
        &self,
        id: &TaskId,
        lifecycle: Lifecycle,
        runtime: Runtime,
        turn: Turn,
        updated_at: &str,
    ) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        (task.lifecycle, task.runtime, task.turn) = (lifecycle, runtime, turn);
        if lifecycle == Lifecycle::Done {
            task.completed_at = Some(updated_at.to_owned());
        }
        updated_at.clone_into(&mut task.updated_at);
        Ok(())
    }

    fn set_runtime(&self, id: &TaskId, info: &RuntimeInfo, updated_at: &str) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        task.runtime_id.clone_from(&info.runtime_id);
        (task.runtime, task.recovery, task.claude_started) = (info.runtime, info.recovery, info.claude_started);
        updated_at.clone_into(&mut task.updated_at);
        Ok(())
    }

    fn add_reply(&self, id: &TaskId, body: &str, _created_at: &str, keep: usize) -> Result<(), AppError> {
        let mut all = self.replies.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        all.push((id.clone(), body.to_owned()));
        let mine = all.iter().filter(|(t, _)| t == id).count();
        let mut extra = mine.saturating_sub(keep); // no-mut: counts down while the oldest go
        all.retain(|(t, _)| {
            let old = t == id && extra > 0;
            extra -= usize::from(old);
            !old
        });
        Ok(())
    }

    fn replies(&self, id: &TaskId) -> Result<Vec<String>, AppError> {
        let all = self.replies.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().rev().filter(|(t, _)| t == id).map(|(_, b)| b.clone()).collect())
    }

    fn delete_replies(&self, id: &TaskId) -> Result<(), AppError> {
        self.replies.lock().map_err(|_| AppError::Storage)?.retain(|(t, _)| t != id);
        Ok(())
    }

    fn set_first_prompt(&self, id: &TaskId, prompt: &str) -> Result<(), AppError> {
        let mut all = self.prompts.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        if !all.iter().any(|(t, _)| t == id) {
            all.push((id.clone(), prompt.to_owned()));
        }
        Ok(())
    }

    fn set_pending_title(&self, id: &TaskId, title: &str) -> Result<(), AppError> {
        let mut all = self.pending.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        all.retain(|(t, _)| t != id);
        if !title.is_empty() {
            all.push((id.clone(), title.to_owned()));
        }
        Ok(())
    }

    fn pending_title(&self, id: &TaskId) -> Result<Option<String>, AppError> {
        let all = self.pending.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().find(|(t, _)| t == id).map(|(_, p)| p.clone()))
    }

    fn set_starred(&self, id: &TaskId, at: Option<&str>, updated_at: &str) -> Result<(), AppError> {
        let mut tasks = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        let task = tasks.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
        updated_at.clone_into(&mut task.updated_at);
        let mut all = self.starred.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
        all.retain(|(t, _)| t != id);
        all.extend(at.map(|a| (id.clone(), a.to_owned())));
        Ok(())
    }

    fn starred_at(&self, id: &TaskId) -> Result<Option<String>, AppError> {
        if !self.tasks.lock().map_err(|_| AppError::Storage)?.iter().any(|t| t.id == *id) {
            return Err(AppError::NotFound);
        }
        let all = self.starred.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().find(|(t, _)| t == id).map(|(_, a)| a.clone()))
    }

    fn first_prompt(&self, id: &TaskId) -> Result<String, AppError> {
        let all = self.prompts.lock().map_err(|_| AppError::Storage)?;
        Ok(all.iter().find(|(t, _)| t == id).map(|(_, p)| p.clone()).unwrap_or_default())
    }

    fn open_turn(&self, id: &TaskId, prompt: &str, now: &str) -> Result<(), AppError> {
        self.turns.open(id, prompt, now)
    }

    fn close_turn(&self, id: &TaskId, reply: Option<&str>, now: &str) -> Result<bool, AppError> {
        self.turns.close(id, reply, now)
    }

    fn count_finished_turns(&self, id: &TaskId) -> Result<usize, AppError> {
        self.turns.count_finished(id)
    }

    fn turns(&self, id: &TaskId) -> Result<Vec<TurnRow>, AppError> {
        self.turns.list(id)
    }

    fn delete(&self, id: &TaskId) -> Result<(), AppError> {
        self.turns.remove(id)?;
        self.reminders.remove_task(id)?;
        self.bets.forget_task(id.as_str())?;
        self.inputs.remove_task(id)?;
        self.replies.lock().map_err(|_| AppError::Storage)?.retain(|(t, _)| t != id);
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let before = guard.len();
        guard.retain(|t| t.id != *id);
        if guard.len() == before { Err(AppError::NotFound) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_core::ids::{ClaudeSessionId, SessionName};
    fn tid(n: u8) -> TaskId {
        TaskId::from_bytes([n; 16])
    }

    fn task(id: &TaskId) -> TaskRecord {
        let s = |v: &str| v.to_owned();
        TaskRecord {
            id: id.clone(),
            short_id: id.short_id(),
            title: s("t"),
            slug: s("t"),
            origin: s("o"),
            cwd: s("/"),
            lifecycle: Lifecycle::Open,
            runtime: Runtime::Starting,
            turn: Turn::New,
            runtime_id: None,
            recovery: lobstah_core::state::Recovery::None,
            claude_started: false,
            launch_args: Vec::new(),
            claude_session_id: ClaudeSessionId::from_bytes([0; 16]),
            tmux_session: SessionName::parse("x").unwrap(),
            created_at: s("a"),
            updated_at: s("a"),
            completed_at: None,
        }
    }

    #[test]
    fn a_new_store_is_empty() {
        assert_eq!(MemoryStore::default().list().unwrap(), vec![]);
    }

    #[test]
    fn insert_then_set_title_changes_the_stored_task() {
        let s = MemoryStore::default();
        s.insert(&task(&tid(1))).unwrap();
        s.set_title(&tid(1), "new", "b").unwrap();
        let got = &s.list().unwrap()[0];
        assert_eq!((got.title.as_str(), got.updated_at.as_str()), ("new", "b"));
    }

    #[test]
    fn set_lifecycle_and_delete_change_only_the_named_task() {
        let s = MemoryStore::default();
        s.insert(&task(&tid(1))).unwrap();
        s.insert(&task(&tid(2))).unwrap();
        s.set_lifecycle(&tid(2), Lifecycle::Done, "z").unwrap();
        let got = s.list().unwrap();
        assert_eq!(
            (got[0].lifecycle, got[1].lifecycle, got[1].updated_at.as_str()),
            (Lifecycle::Open, Lifecycle::Done, "z")
        );
        s.delete(&tid(1)).unwrap();
        assert_eq!(s.list().unwrap().len(), 1);
        assert_eq!(s.delete(&tid(1)), Err(AppError::NotFound));
        assert_eq!(s.set_lifecycle(&tid(1), Lifecycle::Done, "z"), Err(AppError::NotFound));
    }

    #[test]
    fn set_states_changes_only_the_named_task() {
        let s = MemoryStore::default();
        s.insert(&task(&tid(1))).unwrap();
        s.insert(&task(&tid(2))).unwrap();
        s.set_states(&tid(2), Runtime::Live, Turn::Working, "z").unwrap();
        let got = s.list().unwrap();
        assert_eq!((got[0].runtime, got[0].turn), (Runtime::Starting, Turn::New));
        assert_eq!((got[1].runtime, got[1].turn, got[1].updated_at.as_str()), (Runtime::Live, Turn::Working, "z"));
        assert_eq!(s.set_states(&tid(3), Runtime::None, Turn::New, "z"), Err(AppError::NotFound));
    }

    #[test]
    fn set_ended_changes_the_three_fields_and_the_time_of_the_named_task() {
        let s = MemoryStore::default();
        s.insert(&task(&tid(1))).unwrap();
        s.insert(&task(&tid(2))).unwrap();
        s.set_ended(&tid(2), Lifecycle::Done, Runtime::None, Turn::Waiting, "z").unwrap();
        let got = s.list().unwrap();
        assert_eq!((got[0].lifecycle, got[0].runtime, got[0].turn), (Lifecycle::Open, Runtime::Starting, Turn::New));
        assert_eq!((got[1].lifecycle, got[1].runtime, got[1].turn), (Lifecycle::Done, Runtime::None, Turn::Waiting));
        assert_eq!(got[1].updated_at, "z");
        assert_eq!(s.set_ended(&tid(3), Lifecycle::Done, Runtime::None, Turn::New, "z"), Err(AppError::NotFound));
    }

    #[test]
    fn set_runtime_changes_only_the_named_task() {
        let s = MemoryStore::default();
        s.insert(&task(&tid(1))).unwrap();
        s.insert(&task(&tid(2))).unwrap();
        let info = RuntimeInfo {
            runtime_id: None,
            runtime: Runtime::Paused,
            recovery: lobstah_core::state::Recovery::Resumable,
            claude_started: true,
        };
        s.set_runtime(&tid(2), &info, "z").unwrap();
        let got = s.list().unwrap();
        assert_eq!((got[0].runtime, got[0].claude_started), (Runtime::Starting, false));
        assert_eq!((got[1].runtime, got[1].claude_started, got[1].updated_at.as_str()), (Runtime::Paused, true, "z"));
        assert_eq!(s.set_runtime(&tid(3), &info, "z"), Err(AppError::NotFound));
    }

    #[test]
    fn set_title_on_a_missing_id_is_not_found() {
        assert_eq!(MemoryStore::default().set_title(&tid(3), "x", "b"), Err(AppError::NotFound));
    }
}
