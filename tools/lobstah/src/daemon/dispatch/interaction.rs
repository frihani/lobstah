//! The `interaction.open` and `interaction.outcome` methods (SPEC 27). No tool input is logged.

use super::*;
use lobstah_tasks::Outcome;

#[derive(Deserialize)]
pub(super) struct OpenParams {
    #[serde(default)]
    task_id: String,
    #[serde(default)]
    runtime_id: String,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    tool_name: String,
    #[serde(default)]
    detail: String,
}

#[derive(Deserialize)]
pub(super) struct OutcomeParams {
    id: i64,
}

pub(super) fn open_response(tasks: &Tasks, p: &OpenParams) -> Result<Value, AppError> {
    let (task_id, runtime_id) = (TaskId::parse(&p.task_id).ok(), RuntimeId::parse(&p.runtime_id).ok());
    let Ok(session) = ClaudeSessionId::parse(&p.session_id) else { return Ok(json!({"id": null})) };
    let opened = tasks.permission_open(task_id.as_ref(), runtime_id.as_ref(), &session, &p.tool_name, &p.detail)?;
    Ok(opened.map_or_else(|| json!({"id": null}), |o| json!({"id": o.id, "wait_ms": o.wait_ms})))
}

pub(super) fn outcome_response(tasks: &Tasks, p: &OutcomeParams) -> Value {
    let state = match tasks.interaction_outcome(p.id) {
        Outcome::Pending => "pending",
        Outcome::Allow => "allow",
        Outcome::Deny => "deny",
        Outcome::NoDecision => "none",
    };
    json!({"state": state})
}
