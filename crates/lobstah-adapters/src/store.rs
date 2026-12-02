//! The in-memory task store, for tests of the layers above. The daemon uses `SqliteStore`.

use std::sync::Mutex;

use lobstah_app::{AppError, TaskRecord, TaskStore};
use lobstah_domain::state::{Runtime, Turn};
use lobstah_domain::task::Lifecycle;

/// Keeps tasks in memory. State is lost when the process ends.
#[derive(Default)]
pub struct MemoryStore {
    tasks: Mutex<Vec<TaskRecord>>,
}

impl TaskStore for MemoryStore {
    fn insert(&self, task: &TaskRecord) -> Result<(), AppError> {
        self.tasks.lock().map_err(|_| AppError::Storage)?.push(task.clone());
        Ok(())
    }

    fn list(&self) -> Result<Vec<TaskRecord>, AppError> {
        Ok(self.tasks.lock().map_err(|_| AppError::Storage)?.clone())
    }

    fn set_title(&self, id: &str, title: &str, updated_at: &str) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == id).ok_or(AppError::NotFound)?;
        title.clone_into(&mut task.title);
        updated_at.clone_into(&mut task.updated_at);
        Ok(())
    }

    fn set_lifecycle(&self, id: &str, lifecycle: Lifecycle, updated_at: &str) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == id).ok_or(AppError::NotFound)?;
        task.lifecycle = lifecycle;
        updated_at.clone_into(&mut task.updated_at);
        Ok(())
    }

    fn set_states(&self, id: &str, runtime: Runtime, turn: Turn, updated_at: &str) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == id).ok_or(AppError::NotFound)?;
        (task.runtime, task.turn) = (runtime, turn);
        updated_at.clone_into(&mut task.updated_at);
        Ok(())
    }

    fn set_ended(
        &self,
        id: &str,
        lifecycle: Lifecycle,
        runtime: Runtime,
        turn: Turn,
        updated_at: &str,
    ) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let task = guard.iter_mut().find(|t| t.id == id).ok_or(AppError::NotFound)?;
        (task.lifecycle, task.runtime, task.turn) = (lifecycle, runtime, turn);
        updated_at.clone_into(&mut task.updated_at);
        Ok(())
    }

    fn delete(&self, id: &str) -> Result<(), AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let before = guard.len();
        guard.retain(|t| t.id != id);
        if guard.len() == before { Err(AppError::NotFound) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task(id: &str) -> TaskRecord {
        let s = |v: &str| v.to_owned();
        TaskRecord {
            id: s(id),
            short_id: s("s"),
            title: s("t"),
            slug: s("t"),
            origin: s("o"),
            cwd: s("/"),
            lifecycle: Lifecycle::Open,
            runtime: Runtime::Starting,
            turn: Turn::New,
            runtime_id: s("rt"),
            claude_session_id: s("c"),
            tmux_session: s("x"),
            created_at: s("a"),
            updated_at: s("a"),
        }
    }

    #[test]
    fn a_new_store_is_empty() {
        assert_eq!(MemoryStore::default().list().unwrap(), vec![]);
    }

    #[test]
    fn insert_then_set_title_changes_the_stored_task() {
        let s = MemoryStore::default();
        s.insert(&task("a")).unwrap();
        s.set_title("a", "new", "b").unwrap();
        let got = &s.list().unwrap()[0];
        assert_eq!((got.title.as_str(), got.updated_at.as_str()), ("new", "b"));
    }

    #[test]
    fn set_lifecycle_and_delete_change_only_the_named_task() {
        let s = MemoryStore::default();
        s.insert(&task("a")).unwrap();
        s.insert(&task("b")).unwrap();
        s.set_lifecycle("b", Lifecycle::Done, "z").unwrap();
        let got = s.list().unwrap();
        assert_eq!(
            (got[0].lifecycle, got[1].lifecycle, got[1].updated_at.as_str()),
            (Lifecycle::Open, Lifecycle::Done, "z")
        );
        s.delete("a").unwrap();
        assert_eq!(s.list().unwrap().len(), 1);
        assert_eq!(s.delete("a"), Err(AppError::NotFound));
        assert_eq!(s.set_lifecycle("a", Lifecycle::Done, "z"), Err(AppError::NotFound));
    }

    #[test]
    fn set_states_changes_only_the_named_task() {
        let s = MemoryStore::default();
        s.insert(&task("a")).unwrap();
        s.insert(&task("b")).unwrap();
        s.set_states("b", Runtime::Live, Turn::Working, "z").unwrap();
        let got = s.list().unwrap();
        assert_eq!((got[0].runtime, got[0].turn), (Runtime::Starting, Turn::New));
        assert_eq!((got[1].runtime, got[1].turn, got[1].updated_at.as_str()), (Runtime::Live, Turn::Working, "z"));
        assert_eq!(s.set_states("c", Runtime::None, Turn::New, "z"), Err(AppError::NotFound));
    }

    #[test]
    fn set_ended_changes_the_three_fields_and_the_time_of_the_named_task() {
        let s = MemoryStore::default();
        s.insert(&task("a")).unwrap();
        s.insert(&task("b")).unwrap();
        s.set_ended("b", Lifecycle::Done, Runtime::None, Turn::Waiting, "z").unwrap();
        let got = s.list().unwrap();
        assert_eq!((got[0].lifecycle, got[0].runtime, got[0].turn), (Lifecycle::Open, Runtime::Starting, Turn::New));
        assert_eq!((got[1].lifecycle, got[1].runtime, got[1].turn), (Lifecycle::Done, Runtime::None, Turn::Waiting));
        assert_eq!(got[1].updated_at, "z");
        assert_eq!(s.set_ended("c", Lifecycle::Done, Runtime::None, Turn::New, "z"), Err(AppError::NotFound));
    }

    #[test]
    fn set_title_on_a_missing_id_is_not_found() {
        assert_eq!(MemoryStore::default().set_title("zz", "x", "b"), Err(AppError::NotFound));
    }
}
