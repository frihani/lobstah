//! The `task.delete` method (SPEC section 31.1). The folder is never touched: this reads it only to report.

use super::*;

#[derive(Deserialize)]
pub(super) struct DeleteParams {
    selector: String,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    force: bool,
}

/// The planned folder path of the task with this exact id and whether it exists. Read only.
fn folder_facts(tasks: &Tasks, id: &str) -> Result<(String, bool), AppError> {
    let path = tasks.task_paths()?.into_iter().find(|(t, _)| t.as_str() == id).map(|(_, p)| p).unwrap_or_default();
    let exists = !path.is_empty() && std::fs::symlink_metadata(&path).is_ok();
    Ok((path, exists))
}

/// The report of the first call. It changes nothing.
fn preview(tasks: &Tasks, t: &TaskRecord) -> Result<Value, AppError> {
    let (path, exists) = folder_facts(tasks, t.id.as_str())?;
    // no-mut: the working flag is added below
    let mut out = json!({
        "task_id": t.id.as_str(), "title": t.title, "needs_confirmation": true, "created_at": t.created_at,
        "lifecycle": t.lifecycle.as_str(), "turn": t.turn.as_str(),
        "task_path": path, "folder_exists": exists, "live": tasks.session_alive(t),
        "turns": tasks.finished_turns(&t.id)?,
    });
    if needs_force(States { runtime: t.runtime, turn: t.turn }) {
        out["working"] = json!(true);
    }
    Ok(out)
}

pub(super) fn delete_response(tasks: &Tasks, p: &DeleteParams) -> Result<Value, AppError> {
    // The folder facts are read just before the delete, so the result states what the daemon saw.
    let seen = if p.confirm { Some(folder_facts(tasks, p.selector.trim())?) } else { None };
    Ok(match tasks.delete_task(&p.selector, p.confirm, force_of(p.force))? {
        Deleted::Preview(t) => preview(tasks, &t)?,
        Deleted::Removed(t) => {
            let (path, exists) = seen.unwrap_or_default();
            json!({"task_id": t.id.as_str(), "title": t.title, "task_path": path, "folder_exists": exists})
        }
    })
}
