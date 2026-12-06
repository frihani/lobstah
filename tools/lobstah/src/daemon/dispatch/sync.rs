//! The `task.sync` method.

use super::*;
use lobstah_tasks::SyncReport;

#[derive(Deserialize, Default)]
struct SyncParams {
    #[serde(default)]
    dry_run: bool,
}

/// `task.sync`. A failed session list is `INTERNAL` with a fixed prefix. Empty fields are left out (SPEC 78.1).
pub(super) fn sync_response(tasks: &Tasks, id: &str, params: &Value) -> Response {
    let raw = if params.is_null() { json!({}) } else { params.clone() };
    let p: SyncParams = match serde_json::from_value(raw) {
        Ok(p) => p,
        Err(e) => return Response::fail(id, ErrorCode::InvalidRequest, &format!("invalid params: {e}")),
    };
    let result = tasks.sync(p.dry_run).and_then(|r| {
        log_failed(&r);
        Ok((views(tasks, &r.interrupted)?, r.contradictions))
    });
    match result {
        Ok((interrupted, contradictions)) => {
            let fields = [
                ("dry_run", p.dry_run.then_some(json!(true))),
                ("interrupted", (!interrupted.is_empty()).then(|| json!(interrupted))),
                ("contradictions", (!contradictions.is_empty()).then(|| json!(contradictions))),
            ];
            Response::ok(
                id,
                fields
                    .into_iter()
                    .filter_map(|(k, v)| Some((k.to_owned(), v?)))
                    .collect::<serde_json::Map<_, _>>()
                    .into(),
            )
        }
        Err(AppError::Runtime) => {
            Response::fail(id, ErrorCode::Internal, &format!("list tmux sessions: {}", AppError::Runtime))
        }
        Err(e) => Response::fail(id, code_for(&e), &e.to_string()),
    }
}

/// One warning line per task whose tier 2 write failed. It names the short id only (SPEC 78 rules 15 and 19).
fn log_failed(report: &SyncReport) {
    let log = log_sink();
    for short in &report.runtime_failed {
        log(&format!("lobstah: sync: runtime write failed for task {short}, skipped"));
    }
    for short in &report.turn_failed {
        log(&format!("lobstah: sync: turn write failed for task {short}, runtime written"));
    }
}
