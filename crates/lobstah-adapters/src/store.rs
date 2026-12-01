//! Task stores. The in-memory store is real and tested. SQLite replaces it in a later slice.

use std::sync::Mutex;

use lobstah_app::{AppError, TaskRecord, TaskStore};

/// Keeps tasks in memory. State is lost when the process ends.
#[derive(Default)]
pub struct MemoryStore {
    tasks: Mutex<Vec<TaskRecord>>,
}

impl MemoryStore {
    /// A store that starts with `tasks`.
    pub fn with_tasks(tasks: Vec<TaskRecord>) -> Self {
        Self { tasks: Mutex::new(tasks) }
    }
}

impl TaskStore for MemoryStore {
    fn list(&self) -> Result<Vec<TaskRecord>, AppError> {
        Ok(self.tasks.lock().map_err(|_| AppError::Storage)?.clone())
    }

    fn rename(&self, selector: &str, title: &str) -> Result<TaskRecord, AppError> {
        let mut guard = self.tasks.lock().map_err(|_| AppError::Storage)?; // no-mut: the guard is edited in place
        let find = |pred: &dyn Fn(&TaskRecord) -> bool| -> Vec<usize> {
            guard.iter().enumerate().filter(|(_, t)| pred(t)).map(|(i, _)| i).collect()
        };
        let exact = find(&|t| t.id == selector);
        let hits = if exact.len() == 1 { exact } else { find(&|t| t.id.starts_with(selector)) };
        match hits.as_slice() {
            [] => Err(AppError::NotFound),
            [index] => {
                let task = guard.get_mut(*index).ok_or(AppError::NotFound)?;
                title.clone_into(&mut task.title);
                Ok(task.clone())
            }
            _ => Err(AppError::Ambiguous),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, title: &str) -> TaskRecord {
        TaskRecord { id: id.to_owned(), title: title.to_owned() }
    }

    fn store() -> MemoryStore {
        MemoryStore::with_tasks(vec![task("abc1", "one"), task("abd2", "two"), task("ab", "short")])
    }

    #[test]
    fn a_new_store_is_empty() {
        assert_eq!(MemoryStore::default().list().unwrap(), vec![]);
    }

    #[test]
    fn rename_by_unique_prefix_changes_the_title() {
        let s = store();
        let done = s.rename("abc", "renamed").unwrap();
        assert_eq!(done, task("abc1", "renamed"));
        assert_eq!(s.list().unwrap()[0].title, "renamed");
    }

    #[test]
    fn an_exact_id_wins_over_longer_matches() {
        let s = store();
        assert_eq!(s.rename("ab", "x").unwrap().id, "ab");
    }

    #[test]
    fn a_shared_prefix_is_ambiguous() {
        assert_eq!(store().rename("abd", "x").map(|t| t.id), Ok("abd2".to_owned()));
        assert_eq!(
            MemoryStore::with_tasks(vec![task("q1", "a"), task("q2", "b")]).rename("q", "x"),
            Err(AppError::Ambiguous)
        );
    }

    #[test]
    fn no_match_is_not_found_and_changes_nothing() {
        let s = store();
        assert_eq!(s.rename("zzz", "x"), Err(AppError::NotFound));
        assert_eq!(s.list().unwrap().len(), 3);
    }
}
