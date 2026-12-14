//! The method table: maps one request to one response.

use super::*;

mod bet;
mod create;
mod delete;
mod history;
mod interaction;
mod photo;
mod purge;
mod reminders;
mod search;
mod send;
mod sync;
use create::create_task_response;
use delete::{DeleteParams, delete_response};
use history::{HistoryParams, history_response};
use interaction::{OpenParams, OutcomeParams, open_response, outcome_response};
use photo::photo_response;
use purge::{PurgeParams, purge_response};
use reminders::{
    cancel_response, create_response, fire_due_response, list_response, stop_idle_response, sweep_response,
};
use search::{query_response, reindex_response, tasks_response};
use send::send_response;
use sync::sync_response;

/// Maps an app error to a wire code. The one place this mapping lives.
pub fn code_for(error: &AppError) -> ErrorCode {
    match error {
        AppError::NotFound => ErrorCode::TaskNotFound,
        AppError::Ambiguous => ErrorCode::AmbiguousTask,
        AppError::InvalidInput(_) => ErrorCode::InvalidRequest,
        AppError::InvalidTransition => ErrorCode::InvalidTransition,
        AppError::Working => ErrorCode::ConfirmationRequired,
        AppError::TaskDone => ErrorCode::TaskDone,
        AppError::RecoveryRequired => ErrorCode::RecoveryRequired,
        AppError::Storage | AppError::Runtime => ErrorCode::Internal,
    }
}

fn task_json(task: &TaskRecord, alive: bool, task_path: &str) -> Value {
    json!({
        "id": task.id.as_str(),
        "short_id": task.short_id.as_str(),
        "title": task.title,
        "slug": task.slug,
        "task_path": task_path,
        "origin": task.origin,
        "lifecycle": task.lifecycle.as_str(),
        "runtime": task.runtime.as_str(),
        "turn": task.turn.as_str(),
        "root_cwd": task.cwd,
        "claude_session_id": task.claude_session_id.as_str(),
        "tmux_session": task.tmux_session.as_str(),
        "created_at": task.created_at,
        "updated_at": task.updated_at,
        "completed_at": task.completed_at,
        "recovery": task.recovery.as_str(),
        "tmux_alive": alive,
    })
}

/// The task view. `tmux_alive` costs one tmux call for a task that should have a session.
fn view(tasks: &Tasks, task: &TaskRecord, paths: &[(TaskId, String)]) -> Value {
    let path = paths.iter().find(|(id, _)| *id == task.id).map_or("", |(_, p)| p.as_str());
    let mut out = task_json(task, tasks.session_alive(task), path); // no-mut: the count is added below
    if let Ok(pending @ 1..) = tasks.pending_inputs(task) {
        out["pending_inputs"] = json!(pending);
    }
    out["starred_at"] = json!(tasks.starred_at(task).ok().flatten());
    out
}

/// The views of many tasks. The planned paths are read once, and a storage error is an error.
fn views(tasks: &Tasks, list: &[TaskRecord]) -> Result<Vec<Value>, AppError> {
    let paths = tasks.task_paths()?;
    Ok(list.iter().map(|t| view(tasks, t, &paths)).collect())
}

/// The view of one task.
fn one_view(tasks: &Tasks, task: &TaskRecord) -> Result<Value, AppError> {
    Ok(view(tasks, task, &tasks.task_paths()?))
}

#[derive(Deserialize)]
struct RenameParams {
    selector: String,
    title: String,
}

#[derive(Deserialize)]
struct QueueParams {
    selector: String,
    text: String,
    #[serde(default)]
    alert: bool,
}

#[derive(Deserialize)]
struct GetParams {
    selector: String,
}

#[derive(Deserialize)]
struct EscParams {
    selector: String,
    #[serde(default)]
    restart: bool,
}

#[derive(Deserialize)]
struct ForceParams {
    selector: String,
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize)]
struct AttachParams {
    selector: String,
    #[serde(default)]
    reopen: bool,
}

#[derive(Deserialize, Default)]
struct RecoverParams {
    #[serde(default)]
    selector: String,
    #[serde(default)]
    action: String,
}

fn action_of(name: &str) -> Result<RecoverAction, AppError> {
    match name.to_ascii_lowercase().as_str() {
        "" | "report" => Ok(RecoverAction::Report),
        "recover" | "retry" => Ok(RecoverAction::Recover),
        "leave" => Ok(RecoverAction::Leave),
        _ => Err(AppError::InvalidInput("the action must be report, recover or leave")),
    }
}

fn recovered_json(tasks: &Tasks, recovered: &Recovered) -> Result<Value, AppError> {
    Ok(match recovered {
        Recovered::Summary(list) if list.is_empty() => json!({"summary": {}}),
        Recovered::Summary(list) => {
            json!({"summary": {"interrupted": views(tasks, list)?}})
        }
        Recovered::Report(t) => {
            json!({"summary": {}, "report": {"task_id": t.id.as_str(), "title": t.title, "recovery": t.recovery.as_str()}})
        }
        Recovered::Left => json!({"summary": {}, "notice": "Left paused."}),
        Recovered::Session(a) => {
            let notice = if a.resumed {
                "Recovering. Claude resumes the same session."
            } else {
                "The session is already running."
            };
            json!({"summary": {}, "started": a.resumed, "task_id": a.task_id.as_str(), "tmux_session": a.tmux_session.as_str(), "notice": notice})
        }
    })
}

#[derive(Deserialize)]
struct RuntimeParams {
    task_id: String,
    runtime_id: String,
    #[serde(default)]
    clean: bool,
}

fn ids_of(p: &RuntimeParams) -> Result<(TaskId, RuntimeId), AppError> {
    let bad = AppError::InvalidInput("the task id or runtime id is not valid");
    Ok((TaskId::parse(&p.task_id).map_err(|_| bad.clone())?, RuntimeId::parse(&p.runtime_id).map_err(|_| bad)?))
}

#[derive(Deserialize)]
struct HookParams {
    #[serde(default)]
    task_id: String,
    #[serde(default)]
    runtime_id: String,
    event: Value,
}

fn force_of(force: bool) -> Force {
    if force { Force::Yes } else { Force::No }
}

/// Reads the event fields the app uses. The prompt is read for `UserPromptSubmit` and the reply for `Stop`.
/// Other fields stay unread.
fn hook_event_of(event: &Value) -> Result<HookEvent, AppError> {
    let name = event.get("hook_event_name").and_then(Value::as_str);
    let session = event.get("session_id").and_then(Value::as_str).unwrap_or_default();
    match name {
        Some(name) if !name.is_empty() => {
            let prompt = event.get("prompt").and_then(Value::as_str).filter(|_| name == "UserPromptSubmit");
            let prompt = prompt.map(|p| lobstah_core::derive::bounded(p, lobstah_tasks::TURN_TEXT_MAX).to_owned());
            let reply = event.get("last_assistant_message").and_then(Value::as_str).filter(|_| name == "Stop");
            let reply = reply.map(|r| lobstah_core::bang::bounded_reply(r).to_owned());
            let start = |key: &str| event.get(key).and_then(Value::as_str).filter(|_| name == "SessionStart");
            let (source, session_title) =
                (start("source").map(str::to_owned), start("session_title").map(str::to_owned));
            let session_id = ClaudeSessionId::parse(session).ok();
            Ok(HookEvent { name: name.to_owned(), session_id, prompt, reply, source, session_title })
        }
        _ => Err(AppError::InvalidInput("the event has no hook_event_name")),
    }
}

#[derive(Deserialize)]
struct CommandsParams {
    selector: String,
    #[serde(default)]
    limit: Option<usize>,
}

/// The offered commands. The id is the 1-based position: the workspace has no hash, and a new dependency is not allowed.
fn commands_json(task: &TaskRecord, commands: &[String]) -> Value {
    let list: Vec<Value> =
        commands.iter().enumerate().map(|(i, c)| json!({"id": (i + 1).to_string(), "command": c})).collect();
    json!({"task_id": task.id.as_str(), "commands": list})
}

#[derive(Deserialize)]
struct RunParams {
    selector: String,
    command: String,
    source: String,
}

fn run_source(name: &str) -> Result<RunSource, AppError> {
    match name {
        "offer" => Ok(RunSource::Offer),
        "typed" => Ok(RunSource::Typed),
        _ => Err(AppError::InvalidInput("the source must be offer or typed")),
    }
}

#[derive(Deserialize, Default)]
struct ListParams {
    #[serde(default)]
    all: bool,
}

/// Parses params, then runs `f`. A missing params value counts as an empty object.
fn with<T: DeserializeOwned>(id: &str, params: &Value, f: impl FnOnce(T) -> Result<Value, AppError>) -> Response {
    let params = if params.is_null() { json!({}) } else { params.clone() };
    match serde_json::from_value::<T>(params) {
        Err(e) => Response::fail(id, ErrorCode::InvalidRequest, &format!("invalid params: {e}")),
        Ok(p) => match f(p) {
            Ok(value) => Response::ok(id, value),
            Err(e) => Response::fail(id, code_for(&e), &e.to_string()),
        },
    }
}

fn dispatch(state: &State, request: &Request) -> Response {
    let (id, params, tasks) = (request.id.as_str(), &request.params, &state.tasks);
    match request.method.as_str() {
        "daemon.ping" => Response::ok(id, serde_json::to_value(&state.info).unwrap_or(Value::Null)),
        "task.create" => create_task_response(tasks, id, params),
        "task.list" => with(id, params, |p: ListParams| {
            let list = tasks.list_tasks(p.all)?;
            Ok(json!({"tasks": views(tasks, &list)?}))
        }),
        "task.get" => {
            with(id, params, |p: GetParams| Ok(json!({"task": one_view(tasks, &tasks.get_task(&p.selector)?)?})))
        }
        "task.history" => with(id, params, |p: HistoryParams| history_response(tasks, &p)),
        "task.commands" => with(id, params, |p: CommandsParams| {
            let (task, commands) = tasks.task_commands(&p.selector, p.limit)?;
            Ok(commands_json(&task, &commands))
        }),
        "task.run" => with(id, params, |p: RunParams| {
            let task = tasks.run_command(&p.selector, &p.command, run_source(&p.source)?)?;
            Ok(json!({"task_id": task.id.as_str(), "command": p.command, "sent": true}))
        }),
        "task.keep" => with(id, params, |p: GetParams| {
            let k = tasks.keep_task(&p.selector)?;
            Ok(json!({"task_id": k.task.id.as_str(), "task_path": k.path, "created": k.created}))
        }),
        "task.rename" => {
            with(id, params, |p: RenameParams| one_view(tasks, &tasks.rename_task(&p.selector, &p.title)?))
        }
        // Test only: the notifier refuses unless the Telegram base is a loopback override.
        "telegram.queue" => with(id, params, |p: QueueParams| {
            if tasks.queue_notifier_text(&p.selector, &p.text, p.alert)? {
                Ok(json!({"queued": true}))
            } else {
                Err(AppError::InvalidInput("the test queue is off"))
            }
        }),
        "task.complete" => with(id, params, |p: ForceParams| {
            let m = tasks.complete_task(&p.selector, force_of(p.force))?;
            Ok(
                json!({"task_id": m.task.id.as_str(), "short_id": m.task.short_id.as_str(), "title": m.task.title, "already_done": !m.changed}),
            )
        }),
        "task.archive" => with(id, params, |p: ForceParams| {
            let m = tasks.archive_task(&p.selector, force_of(p.force))?;
            let (task_id, short_id, title) = (m.task.id, m.task.short_id, m.task.title);
            Ok(
                json!({"task_id": task_id.as_str(), "short_id": short_id.as_str(), "title": title, "already_archived": !m.changed}),
            )
        }),
        "task.reopen" => with(id, params, |p: GetParams| {
            let m = tasks.reopen_task(&p.selector)?;
            let (task_id, short_id, title) = (m.task.id, m.task.short_id, m.task.title);
            Ok(
                json!({"task_id": task_id.as_str(), "short_id": short_id.as_str(), "title": title, "already_open": !m.changed}),
            )
        }),
        "task.delete" => with(id, params, |p: DeleteParams| delete_response(tasks, &p)),
        "task.purge" => with(id, params, |p: PurgeParams| purge_response(tasks, &p)),
        "task.stop" => with(id, params, |p: GetParams| {
            let (t, was_running) = tasks.stop_report(&p.selector)?;
            let mut out = json!({"task_id": t.id.as_str(), "title": t.title, "lifecycle": t.lifecycle.as_str(), "turn": t.turn.as_str()}); // no-mut: the flag is added below
            if !was_running {
                out["already_stopped"] = json!(true);
            }
            Ok(out)
        }),
        "task.esc" => with(id, params, |p: EscParams| {
            let (t, flag) = match tasks.esc_task(&p.selector, p.restart)? {
                EscOutcome::Idle(t) => (t, Some("already_idle")),
                EscOutcome::Interrupted(t) => (t, None),
                EscOutcome::Restarted(t) => (t, Some("restarted")),
            };
            let mut out = json!({"task_id": t.id.as_str(), "title": t.title, "lifecycle": t.lifecycle.as_str(), "turn": t.turn.as_str()}); // no-mut: the flag is added below
            if let Some(name) = flag {
                out[name] = json!(true);
            }
            Ok(out)
        }),
        "task.attach" => with(id, params, |p: AttachParams| {
            let a = tasks.attach_task(&p.selector, p.reopen)?;
            Ok(
                json!({"task_id": a.task_id.as_str(), "tmux_session": a.tmux_session.as_str(), "runtime_id": a.runtime_id.as_str(), "resumed": a.resumed}),
            )
        }),
        "task.send" => send_response(tasks, id, params),
        "task.send_photo" => photo_response(state, id, params),
        "reminder.create" => create_response(tasks, id, params),
        "reminder.list" => list_response(tasks, id, params),
        "reminder.cancel" => cancel_response(tasks, id, params),
        "reminder.fire_due" => fire_due_response(tasks, id, params),
        "reminder.stop_idle" => stop_idle_response(tasks, id, params),
        method if method.starts_with("bet.") => bet::respond(tasks, id, method, params),
        "telegram.sweep" => sweep_response(tasks, id),
        "search.reindex" => reindex_response(state, id),
        "search.query" => query_response(state, id, params),
        "search.tasks" => tasks_response(state, id, params),
        "task.sync" => sync_response(tasks, id, params),
        "task.recover" => with(id, params, |p: RecoverParams| {
            let action = action_of(&p.action)?;
            recovered_json(tasks, &tasks.recover_task(&p.selector, action)?)
        }),
        "runtime.started" => with(id, params, |p: RuntimeParams| {
            let (task_id, runtime_id) = ids_of(&p)?;
            tasks.runtime_started(&task_id, &runtime_id)?;
            Ok(json!({}))
        }),
        "runtime.exited" => with(id, params, |p: RuntimeParams| {
            let (task_id, runtime_id) = ids_of(&p)?;
            let status = if p.clean { ExitStatus::Success } else { ExitStatus::Failure };
            tasks.runtime_exited(&task_id, &runtime_id, status)?;
            Ok(json!({}))
        }),
        "interaction.open" => with(id, params, |p: OpenParams| open_response(tasks, &p)),
        "interaction.outcome" => with(id, params, |p: OutcomeParams| Ok(outcome_response(tasks, &p))),
        "hook.event" => with(id, params, |p: HookParams| {
            let (task_id, runtime_id) = (TaskId::parse(&p.task_id).ok(), RuntimeId::parse(&p.runtime_id).ok());
            let ids = (task_id.as_ref(), runtime_id.as_ref());
            let before = crate::hook_permission::start::placeholder_before(tasks, ids, &p.event);
            if !crate::telegram_display::handle(tasks, ids, &p.event)? {
                tasks.hook_event(ids.0, ids.1, &hook_event_of(&p.event)?)?;
            }
            let facts = state.start.as_ref();
            let output = crate::hook_permission::start::output(
                tasks,
                facts,
                state.search.as_ref(),
                ids,
                &p.event,
                before.as_ref(),
            );
            Ok(json!({"output": output.unwrap_or_else(|| json!({}))}))
        }),
        other => Response::fail(id, ErrorCode::UnknownMethod, &format!("unknown method: {other}")),
    }
}

/// Turns one frame into the response to send.
pub fn respond(state: &State, frame: &[u8]) -> Response {
    match rpc::parse_request(frame) {
        Ok(request) => dispatch(state, &request),
        Err(response) => response,
    }
}
