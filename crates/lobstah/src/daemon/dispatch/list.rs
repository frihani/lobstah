//! The `task.list` filter. Open only by default, `all` adds done and archived, `done` alone is done and archived.

use super::*;
use lobstah_core::task::Lifecycle;

#[derive(Deserialize, Default)]
pub(super) struct ListParams {
    #[serde(default)]
    all: bool,
    #[serde(default)]
    done: bool,
}

/// The tasks the request selects. `all` wins over `done`.
pub(super) fn selected(tasks: &Tasks, p: &ListParams) -> Result<Vec<TaskRecord>, AppError> {
    let every = tasks.list_tasks(true)?;
    Ok(every.into_iter().filter(|t| keeps(t.lifecycle, p)).collect())
}

fn keeps(lifecycle: Lifecycle, p: &ListParams) -> bool {
    match lifecycle {
        Lifecycle::Open => !p.done || p.all,
        Lifecycle::Done | Lifecycle::Archived => p.all || p.done,
    }
}
