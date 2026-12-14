//! The `bet.open`, `bet.update`, `bet.settle`, `bet.withdraw` and `bet.list` methods (PARITY C5).
//! No claim, rule, note or reason text is logged.

use super::*;
use lobstah_core::bet::Calibration;
use lobstah_tasks::{BetError, BetItem, NewBet};

#[derive(Deserialize)]
struct OpenParams {
    #[serde(default)]
    claim: String,
    #[serde(default)]
    domain: String,
    #[serde(default)]
    confidence: f64,
    #[serde(default)]
    resolves: String,
    #[serde(default)]
    selector: String,
    #[serde(default)]
    due_at: String,
}

#[derive(Deserialize)]
struct UpdateParams {
    #[serde(default)]
    id: String,
    #[serde(default)]
    confidence: f64,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
struct SettleParams {
    #[serde(default)]
    id: String,
    #[serde(default)]
    held: bool,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
struct WithdrawParams {
    #[serde(default)]
    id: String,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize, Default)]
struct ListParams {
    #[serde(default)]
    all: bool,
}

/// The wire code of a bet error.
fn code_of(e: &BetError) -> ErrorCode {
    match e {
        BetError::Invalid(_) => ErrorCode::InvalidRequest,
        BetError::NoSuch(_) => ErrorCode::TaskNotFound,
        BetError::Closed(_) => ErrorCode::AlreadyResolved,
        BetError::Task(inner) => code_for(inner),
    }
}

/// The bet view. A field that is empty is left out.
fn view_json(item: &BetItem) -> Value {
    let r = &item.row;
    let mut out = json!({ // no-mut: optional fields follow
        "id": r.id,
        "domain": r.domain,
        "confidence": r.confidence,
        "claim": r.claim,
        "opened_at": r.opened_at,
        "forecasts": item.forecasts.iter().map(|f| json!({
            "confidence": f.confidence, "stated_at": f.stated_at, "reason": f.reason,
        })).collect::<Vec<_>>(),
    });
    let optional = [
        ("task_id", r.task_id.as_str()),
        ("due_at", r.due_at.as_str()),
        ("resolved_at", r.resolved_at.as_str()),
        ("note", r.note.as_str()),
        ("resolves", r.resolves.as_str()),
    ];
    for (key, text) in optional.into_iter().filter(|(_, t)| !t.is_empty()) {
        out[key] = json!(text);
    }
    if let Some(held) = r.outcome {
        out["outcome"] = json!(held);
    }
    out
}

fn calibration_json(c: &Calibration) -> Value {
    json!({
        "domain": c.domain.as_str(), "resolved": c.resolved, "open": c.open, "revised": c.revised,
        "correct": c.correct, "brier": c.brier, "final_brier": c.final_brier,
        "mean_confidence": c.mean_confidence, "accuracy": c.accuracy,
    })
}

/// Parses params, then runs `f`. A missing params value counts as an empty object.
fn with_params<T: DeserializeOwned>(
    id: &str,
    params: &Value,
    f: impl FnOnce(T) -> Result<Value, BetError>,
) -> Response {
    let raw = if params.is_null() { json!({}) } else { params.clone() };
    match serde_json::from_value::<T>(raw) {
        Err(e) => Response::fail(id, ErrorCode::InvalidRequest, &format!("invalid params: {e}")),
        Ok(p) => f(p).map_or_else(|e| Response::fail(id, code_of(&e), &e.to_string()), |v| Response::ok(id, v)),
    }
}

/// Runs one `bet.*` method.
pub(super) fn respond(tasks: &Tasks, id: &str, method: &str, params: &Value) -> Response {
    match method {
        "bet.open" => with_params(id, params, |p: OpenParams| {
            let new = NewBet {
                claim: &p.claim,
                domain: &p.domain,
                confidence: p.confidence,
                resolves: &p.resolves,
                selector: &p.selector,
                due_at: &p.due_at,
            };
            Ok(view_json(&tasks.open_bet(&new)?))
        }),
        "bet.update" => with_params(id, params, |p: UpdateParams| {
            Ok(view_json(&tasks.update_bet(&p.id, p.confidence, &p.reason)?))
        }),
        "bet.settle" => {
            with_params(id, params, |p: SettleParams| Ok(view_json(&tasks.settle_bet(&p.id, p.held, &p.note)?)))
        }
        "bet.withdraw" => {
            with_params(id, params, |p: WithdrawParams| tasks.withdraw_bet(&p.id, &p.reason).map(|()| json!({})))
        }
        "bet.list" => with_params(id, params, |p: ListParams| {
            let list = tasks.list_bets(p.all)?;
            Ok(json!({
                "bets": list.items.iter().map(view_json).collect::<Vec<_>>(),
                "calibrations": list.calibrations.iter().map(calibration_json).collect::<Vec<_>>(),
            }))
        }),
        other => Response::fail(id, ErrorCode::UnknownMethod, &format!("unknown method: {other}")),
    }
}
