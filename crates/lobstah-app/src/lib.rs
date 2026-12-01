//! Use cases and the port traits that adapters implement.

// Placeholder until this crate uses the dependency. The workspace denies unused dependencies.
use lobstah_domain as _;

use std::fmt;

/// A task as the use cases see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRecord {
    pub id: String,
    pub title: String,
}

/// Why a use case failed. Surfaces map each variant to their own error form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppError {
    /// No task matches the selector.
    NotFound,
    /// More than one task matches the selector.
    Ambiguous,
    /// The input is not acceptable. The text says why.
    InvalidInput(&'static str),
    /// The store cannot be used.
    Storage,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("no task matches the selector"),
            Self::Ambiguous => f.write_str("more than one task matches the selector"),
            Self::InvalidInput(why) => f.write_str(why),
            Self::Storage => f.write_str("the task store is unavailable"),
        }
    }
}

impl std::error::Error for AppError {}

/// The port for task storage. Adapters implement it.
pub trait TaskStore: Send + Sync {
    /// Returns every task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the store cannot be read.
    fn list(&self) -> Result<Vec<TaskRecord>, AppError>;

    /// Sets the title of the one task that `selector` matches.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`], [`AppError::Ambiguous`] or [`AppError::Storage`].
    fn rename(&self, selector: &str, title: &str) -> Result<TaskRecord, AppError>;
}

/// Task use cases over a store.
pub struct Tasks<S> {
    store: S,
}

impl<S: TaskStore> Tasks<S> {
    pub fn new(store: S) -> Self {
        Self { store }
    }

    /// Lists every task.
    ///
    /// # Errors
    ///
    /// Fails when the store fails.
    pub fn list_tasks(&self) -> Result<Vec<TaskRecord>, AppError> {
        self.store.list()
    }

    /// Renames the task that `selector` matches.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for an empty selector or title,
    /// and with the store's error otherwise.
    pub fn rename_task(&self, selector: &str, title: &str) -> Result<TaskRecord, AppError> {
        let (selector, title) = (selector.trim(), title.trim());
        if selector.is_empty() {
            return Err(AppError::InvalidInput("the task selector is empty"));
        }
        if title.is_empty() {
            return Err(AppError::InvalidInput("the title is empty"));
        }
        self.store.rename(selector, title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct Spy {
        renames: AtomicUsize,
    }

    impl TaskStore for Spy {
        fn list(&self) -> Result<Vec<TaskRecord>, AppError> {
            Err(AppError::Storage)
        }

        fn rename(&self, selector: &str, title: &str) -> Result<TaskRecord, AppError> {
            self.renames.fetch_add(1, Ordering::SeqCst);
            Ok(TaskRecord { id: selector.to_owned(), title: title.to_owned() })
        }
    }

    #[test]
    fn rename_trims_and_passes_values_to_the_store() {
        let tasks = Tasks::new(Spy::default());
        let done = tasks.rename_task("  ab ", " New title ").unwrap();
        assert_eq!(done, TaskRecord { id: "ab".to_owned(), title: "New title".to_owned() });
        assert_eq!(tasks.store.renames.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn empty_input_is_rejected_before_the_store() {
        let tasks = Tasks::new(Spy::default());
        assert!(matches!(tasks.rename_task("  ", "x"), Err(AppError::InvalidInput(_))));
        assert!(matches!(tasks.rename_task("ab", "  "), Err(AppError::InvalidInput(_))));
        assert_eq!(tasks.store.renames.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn store_errors_pass_through() {
        assert_eq!(Tasks::new(Spy::default()).list_tasks(), Err(AppError::Storage));
    }
}
