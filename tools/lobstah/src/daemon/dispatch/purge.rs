//! The `task.purge` method (SPEC section 31.2, first half). Only the CLI calls it. No disk access: no folder is touched.

use super::*;

#[derive(Deserialize)]
pub(super) struct PurgeParams {
    #[serde(default)]
    confirm: bool,
    /// The full task ids the caller was shown. Read only when `confirm` is set.
    #[serde(default)]
    ids: Vec<String>,
}

fn brief(list: &[TaskRecord]) -> Vec<Value> {
    list.iter().map(|t| json!({"task_id": t.id.as_str(), "title": t.title})).collect()
}

pub(super) fn purge_response(tasks: &Tasks, p: &PurgeParams) -> Result<Value, AppError> {
    if !p.confirm {
        let found = tasks.purge_candidates()?;
        return Ok(json!({"needs_confirmation": true, "candidates": views(tasks, &found)?}));
    }
    let done = tasks.purge_tasks(&p.ids)?;
    Ok(json!({"deleted": brief(&done.deleted), "skipped": done.skipped, "failed": brief(&done.failed)}))
}
