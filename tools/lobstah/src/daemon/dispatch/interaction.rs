//! The `interaction.open` and `interaction.outcome` methods (SPEC 27). No tool input is logged.

use super::*;
use lobstah_tasks::Outcome;

#[path = "handover.rs"]
mod handover;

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
    /// `question` opens a question card. Anything else is a permission request.
    #[serde(default)]
    kind: String,
    #[serde(default)]
    question: String,
    #[serde(default)]
    options: Vec<OptionParam>,
    /// The plan text of a `plan` request. The daemon cuts it before any write.
    #[serde(default)]
    plan: String,
    #[serde(default)]
    plan_path: String,
}

#[derive(Deserialize)]
pub(super) struct OptionParam {
    #[serde(default)]
    label: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
pub(super) struct OutcomeParams {
    id: i64,
}

/// Whether a terminal attached to the task had input within the window. It runs before the task guard is taken
/// and holds no lock. A zero window, a missing task or a failed query is "not present", never an allow.
fn at_terminal(
    tasks: &Tasks,
    task_id: Option<&TaskId>,
    runtime_id: Option<&RuntimeId>,
    session: &ClaudeSessionId,
) -> bool {
    let Some((name, window)) = tasks.presence_target(task_id, runtime_id, session) else { return false };
    let socket = crate::daemon::Settings::resolve(|key| std::env::var(key).ok()).tmux_socket;
    let activity = lobstah_tmux::client_activity("tmux", &socket, &name);
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let Some(now_s) = since.ok().and_then(|d| i64::try_from(d.as_secs()).ok()) else { return false };
    lobstah_core::presence::present(now_s, activity, window)
}

pub(super) fn open_response(tasks: &Tasks, p: &OpenParams) -> Result<Value, AppError> {
    let (task_id, runtime_id) = (TaskId::parse(&p.task_id).ok(), RuntimeId::parse(&p.runtime_id).ok());
    let Ok(session) = ClaudeSessionId::parse(&p.session_id) else { return Ok(json!({"id": null})) };
    let at_terminal = at_terminal(tasks, task_id.as_ref(), runtime_id.as_ref(), &session);
    let opened = if p.kind == "plan" {
        use lobstah_core::telegram::plan::{PATH_IN_MAX, PLAN_IN_MAX};
        let plan: String = p.plan.chars().take(PLAN_IN_MAX).collect();
        let path: String = p.plan_path.chars().take(PATH_IN_MAX).collect();
        tasks.plan_open(task_id.as_ref(), runtime_id.as_ref(), &session, &path, &plan, at_terminal)?
    } else if p.kind == "question" {
        let options: Vec<(String, String)> =
            p.options.iter().map(|o| (o.label.clone(), o.description.clone())).collect();
        tasks.question_open(task_id.as_ref(), runtime_id.as_ref(), &session, &p.question, &options, at_terminal)?
    } else {
        tasks.permission_open(task_id.as_ref(), runtime_id.as_ref(), &session, &p.tool_name, &p.detail, at_terminal)?
    };
    Ok(opened.map_or_else(|| json!({"id": null}), |o| json!({"id": o.id, "wait_ms": o.wait_ms})))
}

pub(super) fn outcome_response(tasks: &Tasks, p: &OutcomeParams) -> Value {
    handover::check(tasks, p.id);
    let state = match tasks.interaction_outcome(p.id) {
        Outcome::Choice(index) => return json!({"state": "choice", "index": index}),
        Outcome::Pending => "pending",
        Outcome::Allow => "allow",
        Outcome::Deny => "deny",
        Outcome::NoDecision => "none",
    };
    json!({"state": state})
}
