//! The pure mapping from Go rows to a Rust task record, or a named reason to skip the task.

use std::fmt;

use lobstah_core::ids::{ClaudeSessionId, SessionName, TaskId};
use lobstah_core::naming;
use lobstah_core::state::{Recovery, Runtime, Turn, classify_lost};
use lobstah_core::task::Lifecycle;
use lobstah_tasks::TaskRecord;

use crate::time::normalize;

/// One row of the Go `tasks` table, the columns the mapping reads.
#[derive(Clone, Debug, Default)]
pub struct GoTask {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub origin: String,
    pub lifecycle: String,
    pub turn: String,
    pub runtime: String,
    pub recovery: String,
    pub root_cwd: String,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub archived_at: Option<String>,
    pub launch_args_json: String,
}

/// One row of the Go `claude_sessions` table.
#[derive(Clone, Debug, Default)]
pub struct GoSession {
    pub id: String,
    pub sequence: i64,
    pub transcript_path: Option<String>,
    pub adopted: bool,
    pub active: bool,
}

/// One row of the Go `runtimes` table.
#[derive(Clone, Debug, Default)]
pub struct GoRuntime {
    pub id: String,
    pub tmux_session: String,
    pub state: String,
    pub started_at: String,
}

/// Everything the mapping needs for one task.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    pub task: &'a GoTask,
    pub session: Option<&'a GoSession>,
    pub runtime: Option<&'a GoRuntime>,
    pub has_turn: bool,
}

/// Why a task is not imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    BadId,
    EmptyField(&'static str),
    UnknownValue { field: &'static str, value: String },
    NoSession,
    BadSessionId(String),
    NoRuntime,
    BadSessionName(String),
    DuplicateSession(String),
    BadTime(String),
    BadLaunchArgs,
}

impl fmt::Display for Skip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadId => f.write_str("the id is not a UUID"),
            Self::EmptyField(name) => write!(f, "{name} is empty"),
            Self::UnknownValue { field, value } => write!(f, "unknown {field} value {value:?}"),
            Self::NoSession => f.write_str("no Claude session row"),
            Self::BadSessionId(v) => write!(f, "the Claude session id {v:?} is not a lowercase UUID"),
            Self::NoRuntime => f.write_str("no runtime row"),
            Self::BadSessionName(v) => write!(f, "the tmux session name {v:?} is not valid"),
            Self::DuplicateSession(v) => write!(f, "the tmux session name {v} is used by an earlier task"),
            Self::BadTime(v) => write!(f, "the time {v:?} does not parse"),
            Self::BadLaunchArgs => f.write_str("the launch arguments are not a JSON list of strings"),
        }
    }
}

/// The active session with the highest sequence, else the highest sequence.
pub fn pick_session(sessions: &[GoSession]) -> Option<&GoSession> {
    sessions.iter().max_by_key(|s| (s.active, s.sequence))
}

/// The newest runtime: latest start time, then highest id.
pub fn pick_runtime(runtimes: &[GoRuntime]) -> Option<&GoRuntime> {
    runtimes.iter().max_by(|a, b| (&a.started_at, &a.id).cmp(&(&b.started_at, &b.id)))
}

fn unknown(field: &'static str, value: &str) -> Skip {
    Skip::UnknownValue { field, value: value.to_owned() }
}

fn nonempty(field: &'static str, value: &str) -> Result<String, Skip> {
    if value.is_empty() { Err(Skip::EmptyField(field)) } else { Ok(value.to_owned()) }
}

/// The runtime and recovery to store. No imported task is STARTING or LIVE, because no session exists.
fn states(lifecycle: Lifecycle, runtime: Runtime, recovery: &str, turn: Turn) -> Result<(Runtime, Recovery), Skip> {
    if matches!(recovery, "SALVAGEABLE" | "RECOVERY_FAILED") {
        // A closed task must not appear in `recover`.
        return Ok(if lifecycle == Lifecycle::Open {
            (Runtime::Interrupted, Recovery::InterruptedWork)
        } else {
            (Runtime::None, Recovery::None)
        });
    }
    let parsed = Recovery::parse(recovery).ok_or_else(|| unknown("recovery", recovery))?;
    Ok(match (runtime, lifecycle) {
        (Runtime::Starting | Runtime::Live, Lifecycle::Open) => classify_lost(turn),
        (Runtime::Starting | Runtime::Live, _) => (Runtime::None, Recovery::None),
        _ => (runtime, parsed),
    })
}

fn launch_args(json: &str) -> Result<Vec<String>, Skip> {
    if json.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str::<Vec<String>>(json).map_err(|_| Skip::BadLaunchArgs)
}

fn time(text: &str) -> Result<String, Skip> {
    normalize(text).ok_or_else(|| Skip::BadTime(text.to_owned()))
}

fn completed(lifecycle: Lifecycle, t: &GoTask, updated: &str) -> Option<String> {
    let first = t.completed_at.as_deref().and_then(normalize);
    match lifecycle {
        Lifecycle::Open => None,
        Lifecycle::Done => first.or_else(|| Some(updated.to_owned())),
        Lifecycle::Archived => first.or_else(|| t.archived_at.as_deref().and_then(normalize)),
    }
}

/// Maps one Go task to a Rust record.
///
/// # Errors
///
/// Returns the first reason the task cannot be imported.
pub fn map_task(f: &Facts<'_>) -> Result<TaskRecord, Skip> {
    let t = f.task;
    let id = TaskId::parse(&t.id.to_ascii_lowercase()).map_err(|_| Skip::BadId)?;
    let short_id = naming::short_id(&id);
    let title = if t.title.is_empty() { naming::untitled(short_id.as_str()) } else { t.title.clone() };
    let slug = if t.slug.is_empty() { naming::slug(&title, short_id.as_str()) } else { t.slug.clone() };
    let origin = nonempty("origin", &t.origin)?;
    let cwd = nonempty("root_cwd", &t.root_cwd)?;
    let lifecycle = Lifecycle::parse(&t.lifecycle).ok_or_else(|| unknown("lifecycle", &t.lifecycle))?;
    let turn = Turn::parse(&t.turn).ok_or_else(|| unknown("turn", &t.turn))?;
    let go_runtime = Runtime::parse(&t.runtime).ok_or_else(|| unknown("runtime", &t.runtime))?;
    let (runtime, recovery) = states(lifecycle, go_runtime, &t.recovery, turn)?;
    let session = f.session.ok_or(Skip::NoSession)?;
    let claude_session_id = ClaudeSessionId::parse(&session.id).map_err(|_| Skip::BadSessionId(session.id.clone()))?;
    let named = f.runtime.ok_or(Skip::NoRuntime)?;
    let tmux_session =
        SessionName::parse(&named.tmux_session).map_err(|_| Skip::BadSessionName(named.tmux_session.clone()))?;
    let created_at = time(&t.created_at)?;
    let updated_at = normalize(&t.updated_at).unwrap_or_else(|| created_at.clone());
    let started = session.transcript_path.as_deref().is_some_and(|p| !p.is_empty())
        || f.has_turn
        || session.adopted
        || go_runtime == Runtime::Live;
    Ok(TaskRecord {
        id,
        short_id,
        title,
        slug,
        origin,
        cwd,
        lifecycle,
        runtime,
        turn,
        runtime_id: None,
        claude_session_id,
        tmux_session,
        completed_at: completed(lifecycle, t, &updated_at),
        created_at,
        updated_at,
        recovery,
        claude_started: started,
        launch_args: launch_args(&t.launch_args_json)?,
    })
}

#[cfg(test)]
mod tests;
