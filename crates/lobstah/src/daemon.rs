//! The single writer of Lobstah state. Owns the Unix socket and the lock.

use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lobstah_adapters::ids::UuidSource;
use lobstah_adapters::sqlite::SqliteStore;
use lobstah_adapters::tmux::TmuxClient;
use lobstah_app::{AppError, Clock, Deleted, Force, HookEvent, LaunchConfig, NewTask, TaskRecord, Tasks};
use lobstah_domain::ids::{ClaudeSessionId, RuntimeId, TaskId};
use lobstah_domain::state::{ExitStatus, States, needs_force};
use rustix::fs::{FlockOperation, Mode, flock};
use rustix::io::Errno;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use signal_hook::consts::{SIGINT, SIGTERM};

use crate::paths::{Dirs, PathError};
use crate::rpc::{self, ErrorCode, FrameError, Request, Response};
use crate::settings;
use crate::timefmt;

const LOCK_NAME: &str = "daemon.lock";
const DB_NAME: &str = "state.db";
const SETTINGS_NAME: &str = "claude-settings.json";
const POLL: Duration = Duration::from_millis(25);
const CONN_TIMEOUT: Duration = Duration::from_secs(5);

/// Why the daemon did not start or stopped with a failure.
#[derive(Debug)]
pub enum DaemonError {
    AlreadyRunning,
    Path(PathError),
    Io(io::Error),
}

impl fmt::Display for DaemonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => f.write_str("a daemon is already running"),
            Self::Path(e) => write!(f, "{e}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl From<io::Error> for DaemonError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<PathError> for DaemonError {
    fn from(e: PathError) -> Self {
        Self::Path(e)
    }
}

/// An exclusive lock on the lock file. Dropping it releases the lock.
#[derive(Debug)]
pub struct Lock {
    _file: File,
}

/// Takes the exclusive, non-blocking lock on `path`.
///
/// # Errors
///
/// Fails with [`DaemonError::AlreadyRunning`] when another holder has the lock.
pub fn try_lock(path: &Path) -> Result<Lock, DaemonError> {
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Lock { _file: file }),
        Err(e) if e == Errno::WOULDBLOCK => Err(DaemonError::AlreadyRunning),
        Err(e) => Err(DaemonError::Io(io::Error::from(e))),
    }
}

/// What the daemon reports about itself in `daemon.ping`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Info {
    pub version: String,
    pub pid: u32,
    pub started_at: String,
    pub socket: String,
}

/// Everything a connection handler reads.
pub struct State {
    tasks: Tasks,
    info: Info,
}

impl State {
    pub fn new(tasks: Tasks, socket: &Path) -> Self {
        let info = Info {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            pid: std::process::id(),
            started_at: timefmt::now_rfc3339(),
            socket: socket.to_string_lossy().into_owned(),
        };
        Self { tasks, info }
    }
}

/// The wall clock, as the app layer sees it.
struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> String {
        timefmt::now_rfc3339()
    }
}

/// Settings read from the environment.
#[derive(Debug, PartialEq, Eq)]
pub struct Settings {
    pub tmux_socket: String,
    pub claude_path: String,
}

impl Settings {
    /// `LOBSTAH_TMUX_SOCKET` (default `lobstah`) and `LOBSTAH_CLAUDE_PATH` (default `claude`).
    pub fn resolve(get: impl Fn(&str) -> Option<String>) -> Self {
        let pick =
            |name: &str, default: &str| get(name).filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_owned());
        Self { tmux_socket: pick("LOBSTAH_TMUX_SOCKET", "lobstah"), claude_path: pick("LOBSTAH_CLAUDE_PATH", "claude") }
    }
}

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

fn task_json(task: &TaskRecord, alive: bool) -> Value {
    json!({
        "id": task.id.as_str(),
        "short_id": task.short_id.as_str(),
        "title": task.title,
        "slug": task.slug,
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
fn view(tasks: &Tasks, task: &TaskRecord) -> Value {
    task_json(task, tasks.session_alive(task))
}

#[derive(Deserialize)]
struct RenameParams {
    selector: String,
    title: String,
}

#[derive(Deserialize)]
struct GetParams {
    selector: String,
}

#[derive(Deserialize)]
struct ForceParams {
    selector: String,
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize)]
struct DeleteParams {
    selector: String,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    force: bool,
}

#[derive(Deserialize)]
struct AttachParams {
    selector: String,
    #[serde(default)]
    reopen: bool,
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

/// Reads the two event fields the app uses. Other fields stay unread.
fn hook_event_of(event: &Value) -> Result<HookEvent, AppError> {
    let name = event.get("hook_event_name").and_then(Value::as_str);
    let session = event.get("session_id").and_then(Value::as_str).unwrap_or_default();
    match name {
        Some(name) if !name.is_empty() => {
            Ok(HookEvent { name: name.to_owned(), session_id: ClaudeSessionId::parse(session).ok() })
        }
        _ => Err(AppError::InvalidInput("the event has no hook_event_name")),
    }
}

#[derive(Deserialize, Default)]
struct ListParams {
    #[serde(default)]
    all: bool,
}

// `initial_prompt` is accepted and ignored until the prompt-injection slice.
#[derive(Deserialize)]
struct CreateParams {
    #[serde(default)]
    origin: String,
    cwd: String,
    #[serde(default)]
    launch_args: Vec<String>,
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
        "task.create" => with(id, params, |p: CreateParams| {
            let input = NewTask { origin: p.origin, cwd: p.cwd, launch_args: p.launch_args };
            let made = tasks.create_task(&input)?;
            Ok(
                json!({"task_id": made.task_id.as_str(), "runtime_id": made.runtime_id.as_str(), "tmux_session": made.tmux_session.as_str()}),
            )
        }),
        "task.list" => with(id, params, |p: ListParams| {
            let list = tasks.list_tasks(p.all)?;
            Ok(json!({"tasks": list.iter().map(|t| view(tasks, t)).collect::<Vec<_>>()}))
        }),
        "task.get" => with(id, params, |p: GetParams| Ok(json!({"task": view(tasks, &tasks.get_task(&p.selector)?)}))),
        "task.rename" => {
            with(id, params, |p: RenameParams| Ok(view(tasks, &tasks.rename_task(&p.selector, &p.title)?)))
        }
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
        "task.delete" => with(id, params, |p: DeleteParams| {
            Ok(match tasks.delete_task(&p.selector, p.confirm, force_of(p.force))? {
                Deleted::Preview(t) => {
                    if needs_force(States { runtime: t.runtime, turn: t.turn }) {
                        let (id, title, at) = (t.id, t.title, t.created_at);
                        json!({"task_id": id.as_str(), "title": title, "needs_confirmation": true, "created_at": at, "working": true})
                    } else {
                        json!({"task_id": t.id.as_str(), "title": t.title, "needs_confirmation": true, "created_at": t.created_at})
                    }
                }
                Deleted::Removed(t) => json!({"task_id": t.id.as_str(), "title": t.title}),
            })
        }),
        "task.stop" => with(id, params, |p: GetParams| {
            let t = tasks.stop_task(&p.selector)?;
            Ok(
                json!({"task_id": t.id.as_str(), "title": t.title, "lifecycle": t.lifecycle.as_str(), "turn": t.turn.as_str()}),
            )
        }),
        "task.attach" => with(id, params, |p: AttachParams| {
            let a = tasks.attach_task(&p.selector, p.reopen)?;
            Ok(
                json!({"task_id": a.task_id.as_str(), "tmux_session": a.tmux_session.as_str(), "runtime_id": a.runtime_id.as_str(), "resumed": a.resumed}),
            )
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
        "hook.event" => with(id, params, |p: HookParams| {
            let (task_id, runtime_id) = (TaskId::parse(&p.task_id).ok(), RuntimeId::parse(&p.runtime_id).ok());
            tasks.hook_event(task_id.as_ref(), runtime_id.as_ref(), &hook_event_of(&p.event)?)?;
            Ok(json!({"output": {}}))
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

fn handle_connection(stream: &UnixStream, state: &State) -> io::Result<()> {
    let until = Instant::now() + rpc::CONNECTION_DEADLINE;
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(CONN_TIMEOUT))?;
    stream.set_write_timeout(Some(CONN_TIMEOUT))?;
    let response = match rpc::read_frame(&mut BufReader::new(rpc::Deadline::new(stream, until))) {
        Ok(frame) => respond(state, &frame),
        Err(FrameError::Empty) => return Ok(()),
        Err(FrameError::TooLarge) => Response::fail("", ErrorCode::MessageTooLarge, "message is larger than 1 MiB"),
        Err(FrameError::Io(e)) => return Err(e),
    };
    (&*stream).write_all(&response.encode())
}

fn serve(listener: &UnixListener, state: &Arc<State>, stop: &AtomicBool) -> io::Result<()> {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let state = Arc::clone(state);
                std::thread::spawn(move || handle_connection(&stream, &state));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(POLL),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Creates the state directory with mode 0700 when it is missing.
///
/// An existing directory with a wider mode is tightened to 0700 when the current user owns it.
fn ensure_state_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = fs::metadata(dir)?;
    if meta.mode() & 0o077 == 0 {
        return Ok(());
    }
    if meta.uid() != rustix::process::geteuid().as_raw() {
        let why = format!("the state directory {} belongs to another user and is not private", dir.display());
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    fs::set_permissions(dir, Permissions::from_mode(0o700))
}

fn remove_socket(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn build_tasks(dirs: &Dirs, socket: &Path, exe: &Path) -> io::Result<Tasks> {
    let settings = Settings::resolve(|name| std::env::var(name).ok());
    let settings_path = dirs.config.join(SETTINGS_NAME);
    fs::create_dir_all(&dirs.config)?;
    settings::ensure(&settings_path, &settings::generate(&exe.to_string_lossy()))?;
    let store = SqliteStore::open(&dirs.state.join(DB_NAME)).map_err(io::Error::other)?;
    let launch = LaunchConfig {
        exe: exe.to_string_lossy().into_owned(),
        claude_path: settings.claude_path,
        settings_path: settings_path.to_string_lossy().into_owned(),
        socket: socket.to_string_lossy().into_owned(),
    };
    let tmux = TmuxClient::new("tmux", &settings.tmux_socket);
    Ok(Tasks::new(Box::new(store), Box::new(tmux), Box::new(SystemClock), Box::new(UuidSource), launch))
}

/// Runs the daemon in the foreground until SIGTERM or SIGINT.
///
/// # Errors
///
/// Fails with [`DaemonError::AlreadyRunning`] when another daemon holds the lock, and with
/// the path or IO error that stopped startup or serving.
pub fn run(dirs: &Dirs, exe: &Path) -> Result<(), DaemonError> {
    let socket = dirs.socket()?;
    ensure_state_dir(&dirs.state)?;
    let _lock = try_lock(&dirs.state.join(LOCK_NAME))?;
    // The store opens before the socket exists, so a refused file leaves nothing of ours behind.
    let tasks = build_tasks(dirs, &socket, exe)?;
    // One boot check, before the socket serves. It reads tmux and never starts or kills a session.
    tasks.reconcile_boot();
    remove_socket(&socket)?;
    let previous = rustix::process::umask(Mode::from_raw_mode(0o177));
    let bound = UnixListener::bind(&socket);
    rustix::process::umask(previous);
    let listener = bound?;
    fs::set_permissions(&socket, Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGTERM, SIGINT] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    let state = Arc::new(State::new(tasks, &socket));
    let served = serve(&listener, &state, &stop);
    let removed = remove_socket(&socket);
    served?;
    removed?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use lobstah_adapters::store::MemoryStore;
    use std::os::unix::fs::MetadataExt;

    fn state_with(titles: &[&str]) -> State {
        let tasks = Tasks::new(
            Box::new(MemoryStore::default()),
            Box::new(NoTmux),
            Box::new(SystemClock),
            Box::new(UuidSource),
            LaunchConfig {
                exe: "/x/lobstah".to_owned(),
                claude_path: "claude".to_owned(),
                settings_path: "/s.json".to_owned(),
                socket: "/x".to_owned(),
            },
        );
        let state = State::new(tasks, Path::new("/run/x.sock"));
        for title in titles {
            let r = ask(&state, "task.create", &json!({"origin": "desktop", "cwd": format!("/w/{title}")}));
            assert!(r.error.is_none(), "{r:?}");
        }
        state
    }

    struct NoTmux;

    impl lobstah_app::Tmux for NoTmux {
        fn create_session(&self, _: &lobstah_app::SessionSpec) -> Result<(), AppError> {
            Ok(())
        }

        fn has_session(&self, _: &lobstah_domain::ids::SessionName) -> Result<bool, AppError> {
            Ok(false)
        }

        fn kill_session(&self, _: &lobstah_domain::ids::SessionName) -> Result<(), AppError> {
            Ok(())
        }
    }

    fn ask(state: &State, method: &str, params: &Value) -> Response {
        let frame = json!({"v": 1, "id": "5", "method": method, "params": params}).to_string();
        respond(state, frame.as_bytes())
    }

    fn code(response: &Response) -> Option<ErrorCode> {
        response.error.as_ref().map(|e| e.code)
    }

    #[test]
    fn second_lock_holder_is_refused_until_the_first_drops() {
        let dir = TestDir::new();
        let path = dir.0.join(LOCK_NAME);
        let first = try_lock(&path).unwrap();
        assert!(matches!(try_lock(&path), Err(DaemonError::AlreadyRunning)));
        drop(first);
        let again = (0..40).find_map(|_| {
            let got = try_lock(&path).ok();
            if got.is_none() {
                std::thread::sleep(Duration::from_millis(50));
            }
            got
        });
        assert!(again.is_some());
    }

    #[test]
    fn the_state_dir_is_created_with_mode_0700() {
        let dir = TestDir::new();
        let target = dir.0.join("a").join("state");
        ensure_state_dir(&target).unwrap();
        assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o700);
    }

    #[test]
    fn a_wider_state_dir_that_we_own_is_tightened_to_0700() {
        let dir = TestDir::new();
        let target = dir.0.join("state");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, Permissions::from_mode(0o755)).unwrap();
        ensure_state_dir(&target).unwrap();
        assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o700);
    }

    #[test]
    fn removing_a_missing_socket_is_fine_and_removing_a_present_one_works() {
        let dir = TestDir::new();
        let path = dir.0.join("s.sock");
        remove_socket(&path).unwrap();
        File::create(&path).unwrap();
        remove_socket(&path).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn attach_resumes_a_task_whose_session_is_gone_and_maps_errors() {
        let s = state_with(&["one"]);
        let v = ask(&s, "task.attach", &json!({"selector": "one"})).result.unwrap();
        assert_eq!(v["resumed"], true);
        assert!(v["tmux_session"].as_str().is_some() && v["runtime_id"].as_str().is_some());
        assert_eq!(code(&ask(&s, "task.attach", &json!({"selector": "nope"}))), Some(ErrorCode::TaskNotFound));
        assert_eq!(task_of(&s, "one")["recovery"], "NONE");
    }

    #[test]
    fn ping_reports_identity() {
        let r = ask(&state_with(&[]), "daemon.ping", &json!({}));
        let result = r.result.unwrap();
        assert_eq!(result["pid"], std::process::id());
        assert_eq!(result["socket"], "/run/x.sock");
        assert_eq!(result["version"], env!("CARGO_PKG_VERSION"));
        assert!(result["started_at"].as_str().unwrap().ends_with('Z'));
        assert_eq!(r.id, "5");
    }

    #[test]
    fn create_list_get_and_rename_round_trip() {
        let s = state_with(&["alpha", "beta"]);
        let list = ask(&s, "task.list", &json!({})).result.unwrap();
        let tasks = list["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0]["lifecycle"], "OPEN");
        assert_eq!(tasks[0]["title"], "alpha");
        let short = tasks[0]["short_id"].as_str().unwrap();
        let got = ask(&s, "task.get", &json!({"selector": short})).result.unwrap();
        assert_eq!(got["task"]["id"], tasks[0]["id"]);
        let renamed = ask(&s, "task.rename", &json!({"selector": "beta", "title": "gamma"})).result.unwrap();
        assert_eq!(renamed["title"], "gamma");
        assert_eq!(ask(&s, "task.list", &json!({})).result.unwrap()["tasks"][1]["title"], "gamma");
    }

    #[test]
    fn create_returns_the_ids_and_the_session_name() {
        let r = ask(&state_with(&[]), "task.create", &json!({"origin": "x", "cwd": "/w/p", "initial_prompt": "hi"}));
        let result = r.result.unwrap();
        assert_eq!(result["task_id"].as_str().unwrap().len(), 36);
        assert_eq!(result["runtime_id"].as_str().unwrap().len(), 36);
        assert!(result["tmux_session"].as_str().unwrap().starts_with("lb-"));
    }

    #[test]
    fn an_initial_prompt_field_is_accepted_and_ignored() {
        let s = state_with(&[]);
        let r = ask(&s, "task.create", &json!({"origin": "x", "cwd": "/w/p", "initial_prompt": "hi", "extra": 1}));
        assert!(r.error.is_none());
        let listed = ask(&s, "task.list", &json!({})).result.unwrap();
        assert_eq!(listed["tasks"].as_array().unwrap().len(), 1);
        assert!(listed["tasks"][0].get("initial_prompt").is_none());
    }

    #[test]
    fn selector_and_bad_params_map_to_wire_codes() {
        let s = state_with(&["q1", "q2"]);
        let get = |sel: &str| code(&ask(&s, "task.get", &json!({"selector": sel})));
        assert_eq!(get("zz"), Some(ErrorCode::TaskNotFound));
        assert_eq!(get("q"), Some(ErrorCode::AmbiguousTask));
        assert_eq!(get("q1"), None);
        assert_eq!(
            code(&ask(&s, "task.rename", &json!({"selector": "q1", "title": " "}))),
            Some(ErrorCode::InvalidRequest)
        );
        assert_eq!(code(&ask(&s, "task.rename", &json!({"selector": 4}))), Some(ErrorCode::InvalidRequest));
        assert_eq!(code(&ask(&s, "task.create", &json!({}))), Some(ErrorCode::InvalidRequest));
    }

    #[test]
    fn lifecycle_methods_change_state_and_report_repeats() {
        let s = state_with(&["one", "two"]);
        let lifecycle =
            |sel: &str| ask(&s, "task.get", &json!({"selector": sel})).result.unwrap()["task"]["lifecycle"].clone();
        let done = ask(&s, "task.complete", &json!({"selector": "one"})).result.unwrap();
        assert_eq!((done["title"].as_str(), done["already_done"].as_bool()), (Some("one"), Some(false)));
        assert_eq!(lifecycle("one"), "DONE");
        assert_eq!(ask(&s, "task.complete", &json!({"selector": "one"})).result.unwrap()["already_done"], true);
        let reopened = ask(&s, "task.reopen", &json!({"selector": "one"})).result.unwrap();
        assert_eq!(reopened["already_open"], false);
        assert_eq!(lifecycle("one"), "OPEN");
        assert_eq!(ask(&s, "task.archive", &json!({"selector": "two"})).result.unwrap()["already_archived"], false);
        assert_eq!(ask(&s, "task.archive", &json!({"selector": "two"})).result.unwrap()["already_archived"], true);
        assert_eq!(lifecycle("two"), "ARCHIVED");
        let hidden = ask(&s, "task.list", &json!({})).result.unwrap();
        assert_eq!(hidden["tasks"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn done_on_an_archived_task_and_bad_selectors_map_to_wire_codes() {
        let s = state_with(&["alpha one", "alpha two"]);
        ask(&s, "task.archive", &json!({"selector": "alpha one"}));
        let done = |sel: &str| code(&ask(&s, "task.complete", &json!({"selector": sel})));
        assert_eq!(done("alpha one"), Some(ErrorCode::InvalidTransition));
        assert_eq!(done("alpha"), Some(ErrorCode::AmbiguousTask));
        assert_eq!(done("zzz"), Some(ErrorCode::TaskNotFound));
        assert_eq!(code(&ask(&s, "task.reopen", &json!({}))), Some(ErrorCode::InvalidRequest));
    }

    #[test]
    fn delete_previews_until_confirmed() {
        let s = state_with(&["one", "two"]);
        let preview = ask(&s, "task.delete", &json!({"selector": "one"})).result.unwrap();
        assert_eq!(preview["needs_confirmation"], true);
        assert!(preview.get("working").is_none(), "{preview}");
        let all = || ask(&s, "task.list", &json!({"all": true})).result.unwrap()["tasks"].as_array().map(Vec::len);
        assert_eq!(all(), Some(2));
        let no = ask(&s, "task.delete", &json!({"selector": "one", "confirm": false})).result.unwrap();
        assert_eq!(no["needs_confirmation"], true);
        assert_eq!(all(), Some(2));
        let gone = ask(&s, "task.delete", &json!({"selector": "one", "confirm": true})).result.unwrap();
        assert_eq!(gone["title"], "one");
        assert!(gone.get("needs_confirmation").is_none());
        assert_eq!(all(), Some(1));
        assert_eq!(
            code(&ask(&s, "task.delete", &json!({"selector": "one", "confirm": true}))),
            Some(ErrorCode::TaskNotFound)
        );
    }

    #[test]
    fn settings_default_and_override() {
        let none = Settings::resolve(|_| None);
        assert_eq!((none.tmux_socket.as_str(), none.claude_path.as_str()), ("lobstah", "claude"));
        let set = Settings::resolve(|n| (n != "LOBSTAH_CLAUDE_PATH").then(|| format!("v-{n}")));
        assert_eq!((set.tmux_socket.as_str(), set.claude_path.as_str()), ("v-LOBSTAH_TMUX_SOCKET", "claude"));
    }

    #[test]
    fn unknown_method_and_wrong_version_are_refused() {
        let s = state_with(&[]);
        assert_eq!(code(&ask(&s, "nope", &json!({}))), Some(ErrorCode::UnknownMethod));
        let r = respond(&s, br#"{"v":2,"id":"9","method":"daemon.ping"}"#);
        assert_eq!((code(&r), r.id.as_str()), (Some(ErrorCode::ProtocolVersion), ""));
    }

    #[test]
    fn every_app_error_has_its_own_code() {
        assert_eq!(code_for(&AppError::NotFound), ErrorCode::TaskNotFound);
        assert_eq!(code_for(&AppError::Ambiguous), ErrorCode::AmbiguousTask);
        assert_eq!(code_for(&AppError::InvalidInput("x")), ErrorCode::InvalidRequest);
        assert_eq!(code_for(&AppError::InvalidTransition), ErrorCode::InvalidTransition);
        assert_eq!(code_for(&AppError::Storage), ErrorCode::Internal);
        assert_eq!(code_for(&AppError::Runtime), ErrorCode::Internal);
        assert_eq!(code_for(&AppError::Working), ErrorCode::ConfirmationRequired);
    }

    fn hook(s: &State, task: &Value, name: &str) -> Response {
        let event = json!({"hook_event_name": name, "session_id": task["claude_session_id"]});
        ask(s, "hook.event", &json!({"task_id": task["id"], "runtime_id": "", "event": event}))
    }

    fn task_of(s: &State, selector: &str) -> Value {
        ask(s, "task.get", &json!({"selector": selector})).result.unwrap()["task"].clone()
    }

    #[test]
    fn hook_events_move_the_runtime_and_the_turn() {
        let s = state_with(&["one"]);
        let task = task_of(&s, "one");
        assert_eq!((task["runtime"].as_str(), task["turn"].as_str()), (Some("STARTING"), Some("NEW")));
        assert_eq!(hook(&s, &task, "SessionStart").result.unwrap(), json!({"output": {}}));
        assert_eq!(task_of(&s, "one")["runtime"], "LIVE");
        assert!(hook(&s, &task, "UserPromptSubmit").error.is_none());
        assert_eq!(task_of(&s, "one")["turn"], "WORKING");
        assert!(hook(&s, &task, "Stop").error.is_none());
        assert_eq!(task_of(&s, "one")["turn"], "WAITING");
        assert!(hook(&s, &task, "SomethingNew").error.is_none());
        assert_eq!(task_of(&s, "one")["turn"], "WAITING");
    }

    #[test]
    fn a_hook_for_an_unknown_task_or_without_a_name_is_refused() {
        let s = state_with(&["one"]);
        let event = json!({"hook_event_name": "Stop", "session_id": "x"});
        let missing = ask(&s, "hook.event", &json!({"task_id": "nope", "runtime_id": "nope", "event": event}));
        assert_eq!(code(&missing), Some(ErrorCode::TaskNotFound));
        let nameless = ask(&s, "hook.event", &json!({"task_id": "x", "event": {"session_id": "x"}}));
        assert_eq!(code(&nameless), Some(ErrorCode::InvalidRequest));
        assert_eq!(code(&ask(&s, "hook.event", &json!({"task_id": "x"}))), Some(ErrorCode::InvalidRequest));
    }

    #[test]
    fn a_working_task_needs_force_to_finish_or_delete() {
        let s = state_with(&["kilo", "mike", "nova"]);
        for name in ["kilo", "mike", "nova"] {
            let task = task_of(&s, name);
            hook(&s, &task, "SessionStart");
            hook(&s, &task, "UserPromptSubmit");
        }
        for method in ["task.complete", "task.archive"] {
            let refused = ask(&s, method, &json!({"selector": "kilo"}));
            assert_eq!(code(&refused), Some(ErrorCode::ConfirmationRequired), "{method}");
            assert_eq!(task_of(&s, "kilo")["lifecycle"], "OPEN");
        }
        let refused = ask(&s, "task.delete", &json!({"selector": "kilo", "confirm": true}));
        assert_eq!(code(&refused), Some(ErrorCode::ConfirmationRequired));
        let preview = ask(&s, "task.delete", &json!({"selector": "kilo"})).result.unwrap();
        assert_eq!((&preview["needs_confirmation"], &preview["working"]), (&json!(true), &json!(true)));

        assert!(ask(&s, "task.complete", &json!({"selector": "kilo", "force": true})).error.is_none());
        assert!(ask(&s, "task.archive", &json!({"selector": "mike", "force": true})).error.is_none());
        assert!(ask(&s, "task.delete", &json!({"selector": "nova", "confirm": true, "force": true})).error.is_none());
        let after = ask(&s, "task.delete", &json!({"selector": "kilo"})).result.unwrap();
        assert!(after.get("working").is_none(), "{after}");
        let done = task_of(&s, "kilo");
        assert_eq!((done["lifecycle"].as_str(), done["runtime"].as_str()), (Some("DONE"), Some("NONE")));
        assert_eq!(task_of(&s, "mike")["runtime"], "NONE");
    }
}
