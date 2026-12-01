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

use lobstah_adapters::store::MemoryStore;
use lobstah_app::{AppError, TaskRecord, Tasks};
use rustix::fs::{FlockOperation, Mode, flock};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use signal_hook::consts::{SIGINT, SIGTERM};

use crate::paths::{Dirs, PathError};
use crate::rpc::{self, ErrorCode, FrameError, Request, Response};
use crate::timefmt;

const LOCK_NAME: &str = "daemon.lock";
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
    tasks: Tasks<MemoryStore>,
    info: Info,
}

impl State {
    pub fn new(tasks: Vec<TaskRecord>, socket: &Path) -> Self {
        let info = Info {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            pid: std::process::id(),
            started_at: timefmt::now_rfc3339(),
            socket: socket.to_string_lossy().into_owned(),
        };
        Self { tasks: Tasks::new(MemoryStore::with_tasks(tasks)), info }
    }
}

/// Maps an app error to a wire code. The one place this mapping lives.
pub fn code_for(error: &AppError) -> ErrorCode {
    match error {
        AppError::NotFound => ErrorCode::TaskNotFound,
        AppError::Ambiguous => ErrorCode::AmbiguousTask,
        AppError::InvalidInput(_) => ErrorCode::InvalidRequest,
        AppError::Storage => ErrorCode::Internal,
    }
}

fn task_json(task: &TaskRecord) -> Value {
    json!({"id": task.id, "title": task.title})
}

#[derive(Deserialize)]
struct RenameParams {
    selector: String,
    title: String,
}

fn dispatch(state: &State, request: &Request) -> Response {
    let id = request.id.as_str();
    let app = |result: Result<Value, AppError>| match result {
        Ok(value) => Response::ok(id, value),
        Err(e) => Response::fail(id, code_for(&e), &e.to_string()),
    };
    match request.method.as_str() {
        "daemon.ping" => Response::ok(id, serde_json::to_value(&state.info).unwrap_or(Value::Null)),
        "task.list" => app(state.tasks.list_tasks().map(|tasks| Value::Array(tasks.iter().map(task_json).collect()))),
        "task.rename" => match serde_json::from_value::<RenameParams>(request.params.clone()) {
            Ok(p) => app(state.tasks.rename_task(&p.selector, &p.title).map(|t| task_json(&t))),
            Err(e) => Response::fail(id, ErrorCode::InvalidRequest, &format!("invalid params: {e}")),
        },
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

/// Runs the daemon in the foreground until SIGTERM or SIGINT.
///
/// # Errors
///
/// Fails with [`DaemonError::AlreadyRunning`] when another daemon holds the lock, and with
/// the path or IO error that stopped startup or serving.
pub fn run(dirs: &Dirs) -> Result<(), DaemonError> {
    let socket = dirs.socket()?;
    ensure_state_dir(&dirs.state)?;
    let _lock = try_lock(&dirs.state.join(LOCK_NAME))?;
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
    let state = Arc::new(State::new(Vec::new(), &socket));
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
    use std::os::unix::fs::MetadataExt;

    fn state_with(ids: &[&str]) -> State {
        let tasks = ids.iter().map(|id| TaskRecord { id: (*id).to_owned(), title: format!("t-{id}") }).collect();
        State::new(tasks, Path::new("/run/x.sock"))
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
    fn list_returns_the_stored_tasks() {
        assert_eq!(ask(&state_with(&[]), "task.list", &json!({})).result, Some(json!([])));
        let r = ask(&state_with(&["ab"]), "task.list", &json!({}));
        assert_eq!(r.result, Some(json!([{"id": "ab", "title": "t-ab"}])));
    }

    #[test]
    fn rename_maps_app_errors_to_wire_codes() {
        let s = state_with(&["q1", "q2"]);
        let rename = |sel: &str, title: &str| code(&ask(&s, "task.rename", &json!({"selector": sel, "title": title})));
        assert_eq!(rename("zz", "x"), Some(ErrorCode::TaskNotFound));
        assert_eq!(rename("q", "x"), Some(ErrorCode::AmbiguousTask));
        assert_eq!(rename("q1", " "), Some(ErrorCode::InvalidRequest));
        assert_eq!(rename("q1", "new"), None);
        assert_eq!(ask(&s, "task.list", &json!({})).result.unwrap()[0]["title"], "new");
    }

    #[test]
    fn rename_with_bad_params_is_invalid_request() {
        let r = ask(&state_with(&[]), "task.rename", &json!({"selector": 4}));
        assert_eq!(code(&r), Some(ErrorCode::InvalidRequest));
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
        assert_eq!(code_for(&AppError::Storage), ErrorCode::Internal);
    }
}
