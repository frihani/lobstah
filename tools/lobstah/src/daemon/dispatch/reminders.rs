//! The `reminder.create`, `reminder.list`, `reminder.cancel`, `reminder.fire_due` and `reminder.stop_idle` methods (SPEC 68.11, 68.12).
//! No prompt text and no id text is logged.

use super::*;
use lobstah_core::reminder;
use lobstah_tasks::{IdleConfig, NewReminder, ReminderError, ReminderItem, idle_secs};
use lobstah_tmux::TmuxClient;

#[derive(Deserialize)]
struct CreateParams {
    #[serde(default)]
    selector: String,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    due_at: String,
    #[serde(default)]
    recur: String,
    #[serde(default)]
    keep_open: bool,
}

#[derive(Deserialize, Default)]
struct ListParams {
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize, Default)]
struct FireParams {
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
struct CancelParams {
    #[serde(default)]
    id: String,
}

/// The wire code of a reminder error. `NOT_FOUND` is not in the code list of this build, so a missing reminder uses `TASK_NOT_FOUND`.
fn code_of(e: &ReminderError) -> ErrorCode {
    match e {
        ReminderError::Invalid(_) => ErrorCode::InvalidRequest,
        ReminderError::NotFound(_) => ErrorCode::TaskNotFound,
        ReminderError::Resolved(_) => ErrorCode::AlreadyResolved,
        ReminderError::Task(inner) => code_for(inner),
    }
}

/// The reminder view (SPEC 68.12). A field that is empty is left out.
fn view_json(item: &ReminderItem) -> Value {
    let r = &item.row;
    let mut out = json!({ // no-mut: optional fields follow
        "id": r.id,
        "short_id": reminder::short_id(&r.id),
        "task_id": r.task_id.as_str(),
        "prompt": reminder::strip(&r.prompt),
        "created_at": r.created_at,
        "due_at": r.due_at,
    });
    let optional = [
        ("task_title", item.task_title.as_str()),
        ("task_short_id", item.task_short_id.as_str()),
        ("fired_at", r.fired_at.as_str()),
        ("fired_via", r.fired_via.as_str()),
        ("recur", r.recur.as_str()),
    ];
    for (key, text) in optional.into_iter().filter(|(_, t)| !t.is_empty()) {
        out[key] = json!(text);
    }
    if !r.cancelled_at.is_empty() {
        out["cancelled"] = json!(true);
    }
    out
}

/// Parses params, then runs `f`. A missing params value counts as an empty object.
fn with_params<T: DeserializeOwned>(
    id: &str,
    params: &Value,
    f: impl FnOnce(T) -> Result<Value, ReminderError>,
) -> Response {
    let raw = if params.is_null() { json!({}) } else { params.clone() };
    match serde_json::from_value::<T>(raw) {
        Err(e) => Response::fail(id, ErrorCode::InvalidRequest, &format!("invalid params: {e}")),
        Ok(p) => f(p).map_or_else(|e| Response::fail(id, code_of(&e), &e.to_string()), |v| Response::ok(id, v)),
    }
}

pub(super) fn create_response(tasks: &Tasks, id: &str, params: &Value) -> Response {
    with_params(id, params, |p: CreateParams| {
        let new = NewReminder {
            selector: &p.selector,
            prompt: &p.prompt,
            due_at: &p.due_at,
            recur: &p.recur,
            keep_open: p.keep_open,
        };
        Ok(view_json(&tasks.create_reminder(&new)?))
    })
}

pub(super) fn list_response(tasks: &Tasks, id: &str, params: &Value) -> Response {
    with_params(id, params, |p: ListParams| {
        let list = tasks.list_reminders(p.all)?;
        Ok(if list.is_empty() {
            json!({})
        } else {
            json!({"reminders": list.iter().map(view_json).collect::<Vec<_>>()})
        })
    })
}

pub(super) fn cancel_response(tasks: &Tasks, id: &str, params: &Value) -> Response {
    with_params(id, params, |p: CancelParams| tasks.cancel_reminder(&p.id).map(|()| json!({})))
}

pub(super) fn fire_due_response(tasks: &Tasks, id: &str, params: &Value) -> Response {
    with_params(id, params, |p: FireParams| {
        let report = tasks.fire_due(&crate::timefmt::now_rfc3339(), p.dry_run)?;
        let mut out = json!({}); // no-mut: the lists that are not empty are added
        for (key, list) in
            [("fired", &report.fired), ("needs_recover", &report.needs_recover), ("turn_failed", &report.turn_failed)]
        {
            if !list.is_empty() {
                out[key] = json!(list.iter().map(view_json).collect::<Vec<_>>());
            }
        }
        Ok(out)
    })
}

/// The topic sweep (SPEC 28). `queued` counts the closes handed to the send loop, which closes each topic later.
pub(super) fn sweep_response(tasks: &Tasks, id: &str) -> Response {
    with_params(id, &json!({}), |_: FireParams| Ok(json!({"queued": tasks.sweep_topics()})))
}

/// The idle stop (SPEC 68.9, 68.11). The threshold comes from the daemon's own environment, never from the caller.
/// `LOBSTAH_IDLE_STOP_SECS` is for the e2e harness. The client query runs on the daemon's tmux socket.
pub(super) fn stop_idle_response(tasks: &Tasks, id: &str, params: &Value) -> Response {
    with_params(id, params, |p: FireParams| {
        let socket = crate::daemon::Settings::resolve(|name| std::env::var(name).ok()).tmux_socket;
        let probe = TmuxClient::new("tmux", &socket);
        let secs = idle_secs(std::env::var("LOBSTAH_IDLE_STOP_SECS").ok().as_deref());
        let cfg = IdleConfig { secs, clients: &probe };
        let stopped = tasks.stop_idle(&crate::timefmt::now_rfc3339(), p.dry_run, &cfg)?;
        let items: Vec<Value> = stopped
            .iter()
            .map(|s| {
                let t = &s.task;
                if p.dry_run {
                    return json!({"task_id": t.id.as_str(), "title": t.title});
                }
                let mut out = json!({"task_id": t.id.as_str(), "title": t.title, "lifecycle": t.lifecycle.as_str(), "turn": t.turn.as_str()}); // no-mut: the flag is added below
                if s.already_stopped {
                    out["already_stopped"] = json!(true);
                }
                out
            })
            .collect();
        Ok(if items.is_empty() { json!({}) } else { json!({"stopped": items}) })
    })
}
