//! `task.history`: the recent turns of a task and, when asked, the text of its live pane.

use super::*;
use lobstah_tasks::{TurnRow, TurnState};

#[derive(Deserialize)]
pub(super) struct HistoryParams {
    selector: String,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    pane: bool,
}

/// `{turns: [{started_at, prompt?, reply?, failed?}], truncated?, pane?}`, oldest turn first.
/// Empty fields and false flags are left out. A turn is `failed` when it is neither completed nor in progress.
pub(super) fn history_response(tasks: &Tasks, p: &HistoryParams) -> Result<Value, AppError> {
    let h = tasks.history(&p.selector, p.limit.unwrap_or(0), p.pane)?;
    let turns: Vec<Value> = h.turns.iter().map(turn_json).collect();
    let mut out = json!({ "turns": turns }); // no-mut: the optional keys are added below
    if h.truncated {
        out["truncated"] = json!(true);
    }
    if let Some(pane) = h.pane {
        out["pane"] = json!(pane);
    }
    Ok(out)
}

fn turn_json(t: &TurnRow) -> Value {
    let mut out = json!({ "started_at": t.started_at }); // no-mut: the optional keys are added below
    if !t.prompt.is_empty() {
        out["prompt"] = json!(t.prompt);
    }
    if !t.reply.is_empty() {
        out["reply"] = json!(t.reply);
    }
    if !matches!(t.state, TurnState::Completed | TurnState::InProgress) {
        out["failed"] = json!(true);
    }
    out
}
