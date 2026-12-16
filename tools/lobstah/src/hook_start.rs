//! The hook output the daemon adds to the `hook.event` reply.
//!
//! `SessionStart` gives the agent snapshot as `additionalContext` and the session title. The first prompt of a
//! task gives the task folder as `additionalContext` and the title. The text of a snapshot goes into the
//! reply only. It is never logged or stored, and a failure logs one fixed line with no file content.

use std::path::Path;

use lobstah_core::agent::{self, Request, Session};
use lobstah_core::config::{self, Agent};
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, TaskId};
use lobstah_tasks::{Search, TaskRecord, Tasks};
use serde_json::{Map, Value, json};

use crate::daemon::StartFacts;
use crate::{agent_files, folders, hook_pointers, timefmt};

#[path = "hook_zone.rs"]
mod zone;

#[cfg(test)]
#[path = "hook_start_tests.rs"]
mod tests;

/// The variable that turns the identity on or off. It wins over `agent.identity`.
pub const IDENTITY_ENV: &str = "LOBSTAH_AGENT_IDENTITY";
/// The title of a task that no prompt has named yet.
const UNTITLED: &str = "Untitled task ";
/// The one log line of a failed snapshot. It names no file and no value.
pub const FAILED_LINE: &str = "lobstah: session start: the agent context was not built";
const MAX_DAYS: i64 = 366;
const DAY: i64 = 86_400;

/// Parses `1`, `t`, `T`, `TRUE`, `true` and `True` as true, and the `0` and `f` forms as false. Other text is not a value.
pub fn parse_bool(text: &str) -> Option<bool> {
    match text {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

/// The identity switch: a valid environment value wins, else the config key. An empty or bad value is ignored.
pub fn identity_on(config: &Agent, env: Option<&str>) -> bool {
    env.and_then(parse_bool).unwrap_or(config.identity)
}

/// Local day stamps `YYYY-MM-DD`, today first. `local_secs` is the UTC clock plus the zone offset.
pub fn local_days(local_secs: i64, count: i64) -> Vec<String> {
    (0..count.clamp(0, MAX_DAYS)).map(|i| timefmt::rfc3339(local_secs - i * DAY).chars().take(10).collect()).collect()
}

/// The local clock in seconds: UTC now plus the zone offset of `tz` (the `TZ` value).
pub(crate) fn local_now(tz: Option<&str>) -> i64 {
    let now = timefmt::epoch_secs(&timefmt::now_rfc3339()).unwrap_or(0);
    now + zone::offset_at(tz, |p| std::fs::read(p).ok(), now)
}

/// The zone offset of `tz` at any UTC instant. It reads the zone file once. UTC when the file is missing or bad.
pub fn offset_fn(tz: Option<&str>) -> impl Fn(i64) -> i64 + use<> {
    let bytes = zone::zone_file(tz).and_then(|p| std::fs::read(p).ok());
    move |t| bytes.as_deref().and_then(|b| zone::offset_in(b, t)).unwrap_or(0)
}

/// What `session_start` needs from outside. Tests pass their own values.
pub struct Setup<'a> {
    pub config_dir: &'a Path,
    pub home: Option<&'a str>,
    pub identity_env: Option<&'a str>,
    pub workspace_env: Option<&'a str>,
    /// UTC seconds plus the local zone offset.
    pub local_secs: i64,
    pub version: &'a str,
}

/// The `hookSpecificOutput` object, or `None` when there is no text and no title. Field names are the Claude hook names.
pub fn hook_output(event: &str, context: &str, title: &str) -> Option<Value> {
    if context.is_empty() && title.is_empty() {
        return None;
    }
    let fields: Map<String, Value> =
        [("hookEventName", event), ("additionalContext", context), ("sessionTitle", title)]
            .into_iter()
            .filter(|(key, value)| *key == "hookEventName" || !value.is_empty())
            .map(|(key, value)| (key.to_owned(), Value::String(value.to_owned())))
            .collect();
    Some(json!({"hookSpecificOutput": fields}))
}

fn snapshot(setup: &Setup<'_>, cfg: &Agent, facts: (&str, &str, &str)) -> String {
    let (title, origin, folder) = facts;
    let Some(root) = agent_files::workspace_root(cfg, setup.workspace_env, setup.home, setup.config_dir) else {
        return String::new();
    };
    let days = local_days(setup.local_secs, cfg.daily_memory_days);
    let files = agent_files::read_files(cfg, &root, &days);
    let session = Session { task_title: title, task_folder: folder, origin, version: setup.version };
    let root_text = root.to_string_lossy();
    agent::render(&Request {
        config: cfg,
        root: &root_text,
        root_is_dir: root.is_dir(),
        session,
        days: &days,
        files: &files,
    })
    .text
}

/// The output of a `SessionStart`: the snapshot when the identity is on, and the title unless it is a placeholder.
/// `task` is `(title, origin)`.
pub fn session_start(setup: &Setup<'_>, cfg: &Agent, task: (&str, &str), folder: &str) -> Option<Value> {
    let title = if task.0.starts_with(UNTITLED) { "" } else { task.0 };
    let context = if identity_on(cfg, setup.identity_env) {
        snapshot(setup, cfg, (title, task.1, folder))
    } else {
        String::new()
    };
    hook_output("SessionStart", &context, title)
}

/// Quotes a title: double quotes, with `\"`, `\\`, `\n`, `\r`, `\t` and `\xNN` for other control bytes.
fn go_quote(text: &str) -> String {
    let body: String = text
        .chars()
        .map(|c| match c {
            '"' => "\\\"".to_owned(),
            '\\' => "\\\\".to_owned(),
            '\n' => "\\n".to_owned(),
            '\r' => "\\r".to_owned(),
            '\t' => "\\t".to_owned(),
            c if c.is_control() => format!("\\x{:02x}", u32::from(c)),
            c => c.to_string(),
        })
        .collect();
    format!("\"{body}\"")
}

/// The output of the prompt that names a task: the title, and the folder path when there is one.
pub fn promotion(title: &str, folder: &str) -> Option<Value> {
    let context = if folder.is_empty() {
        String::new()
    } else {
        format!(
            "This session is Lobstah task {}. Its task folder is {folder}. Put durable notes and artifacts for this task there.",
            go_quote(title)
        )
    };
    hook_output("UserPromptSubmit", &context, title)
}

fn find(tasks: &Tasks, task_id: Option<&TaskId>, runtime_id: Option<&RuntimeId>) -> Option<TaskRecord> {
    let all = tasks.list_tasks(true).ok()?;
    let by_task = all.iter().find(|t| task_id.is_some_and(|id| t.id == *id));
    let by_runtime = all.iter().find(|t| runtime_id.is_some_and(|id| t.runtime_id.as_ref() == Some(id)));
    by_task.or(by_runtime).cloned()
}

fn event_text<'a>(event: &'a Value, key: &str) -> &'a str {
    event.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// True when the event comes from the task's own Claude session.
fn own_session(event: &Value, task: &TaskRecord) -> bool {
    ClaudeSessionId::parse(event_text(event, "session_id")).is_ok_and(|s| s == task.claude_session_id)
}

/// The title a task had before a prompt event, when it still had the placeholder. Read before the event is applied.
pub fn placeholder_before(
    tasks: &Tasks,
    ids: (Option<&TaskId>, Option<&RuntimeId>),
    event: &Value,
) -> Option<TaskRecord> {
    if event_text(event, "hook_event_name") != "UserPromptSubmit" {
        return None;
    }
    find(tasks, ids.0, ids.1).filter(|t| t.title.starts_with(UNTITLED) && own_session(event, t))
}

/// The `agent:` block. No file means the defaults. A file that cannot be read or parsed gives `None`.
pub(crate) fn read_config(dir: &Path) -> Option<Agent> {
    match folders::read_bounded(&dir.join(folders::FILE_NAME)) {
        Ok(text) => config::parse(&text).ok().map(|c| c.agent),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Agent::default()),
        Err(_) => None,
    }
}

fn start_output(tasks: &Tasks, facts: Option<&StartFacts>, task: &TaskRecord) -> Option<Value> {
    let facts = facts?;
    let Some(cfg) = read_config(&facts.config) else {
        crate::daemon::log_sink()(FAILED_LINE);
        return None;
    };
    let folder = tasks.task_paths().ok().and_then(|all| all.into_iter().find(|(id, _)| *id == task.id)).map(|(_, p)| p);
    let now = timefmt::epoch_secs(&timefmt::now_rfc3339()).unwrap_or(0);
    let offset = zone::offset_at(facts.tz.as_deref(), |p| std::fs::read(p).ok(), now);
    let setup = Setup {
        config_dir: &facts.config,
        home: facts.home.as_deref(),
        identity_env: facts.identity.as_deref(),
        workspace_env: facts.workspace.as_deref().filter(|v| !v.is_empty()),
        local_secs: now + offset,
        version: env!("CARGO_PKG_VERSION"),
    };
    session_start(&setup, &cfg, (&task.title, &task.origin), folder.as_deref().unwrap_or_default())
}

/// The first prompt: the promotion output, with the block after `\n\n` (or alone when there is no folder text).
fn first_prompt(title: &str, folder: &str, block: Option<&str>) -> Option<Value> {
    let promoted = promotion(title, folder)?;
    let fields = &promoted["hookSpecificOutput"];
    let context = [fields["additionalContext"].as_str().unwrap_or_default(), block.unwrap_or_default()];
    let joined = context.iter().filter(|c| !c.is_empty()).copied().collect::<Vec<_>>().join("\n\n");
    hook_output("UserPromptSubmit", &joined, title)
}

/// The related-work block for a prompt event. The flag comes from the stored config folder.
fn related(search: Option<&Search>, facts: Option<&StartFacts>, event: &Value, folder: &str) -> Option<String> {
    let enabled = read_config(&facts?.config)?.related_work;
    hook_pointers::resolve_now(event_text(event, "prompt"), folder, search, enabled)
}

/// The hook output for an event that was already applied. `before` is from [`placeholder_before`].
/// `None` is no output. Claude then starts with no extra context. `search` feeds the related-work block.
pub fn output(
    tasks: &Tasks,
    facts: Option<&StartFacts>,
    search: Option<&Search>,
    ids: (Option<&TaskId>, Option<&RuntimeId>),
    event: &Value,
    before: Option<&TaskRecord>,
) -> Option<Value> {
    let name = event_text(event, "hook_event_name");
    if name != "SessionStart" && name != "UserPromptSubmit" {
        return None;
    }
    let task = find(tasks, ids.0, ids.1).filter(|t| own_session(event, t))?;
    if name == "SessionStart" {
        return start_output(tasks, facts, &task);
    }
    let folder = tasks.task_paths().ok().and_then(|all| all.into_iter().find(|(id, _)| *id == task.id)).map(|(_, p)| p);
    let folder = folder.unwrap_or_default();
    let block = related(search, facts, event, &folder);
    if before.is_none() {
        return hook_output("UserPromptSubmit", block.as_deref().unwrap_or_default(), "");
    }
    first_output(&task.title, &folder, block.as_deref())
}

/// The output of a first prompt. A placeholder title gives only the related-work block, as a later prompt does.
fn first_output(title: &str, folder: &str, block: Option<&str>) -> Option<Value> {
    if title.starts_with(UNTITLED) {
        return hook_output("UserPromptSubmit", block.unwrap_or_default(), "");
    }
    first_prompt(title, folder, block)
}
