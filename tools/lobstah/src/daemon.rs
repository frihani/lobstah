//! The single writer of Lobstah state. Owns the Unix socket and the lock.

use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::folder_disk::StdDisk;
use crate::folders;
use crate::ids::UuidSource;
use crate::search_docs::StdDocs;
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, TaskId};
use lobstah_core::state::{ExitStatus, States, needs_force};
use lobstah_database::{SearchDb, SqliteStore};
use lobstah_tasks::{
    AppError, Clock, Deleted, EscOutcome, FolderPlan, Force, HookEvent, LaunchConfig, NewTask, RecoverAction,
    Recovered, RunSource, Search, TaskRecord, Tasks,
};
use rustix::fs::{FlockOperation, Mode, flock};
use rustix::io::Errno;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use signal_hook::consts::{SIGINT, SIGTERM};

use crate::paths::{Dirs, PathError};
use crate::timefmt;
use crate::tmuxconf;
use lobstah_claude::settings;
use lobstah_rpc::{self as rpc, ErrorCode, FrameError, Request, Response};

const LOCK_NAME: &str = "daemon.lock";
pub(crate) const DB_NAME: &str = "state.db";
/// The search index file, next to the task database. It is derived data and needs no backup.
pub(crate) const INDEX_NAME: &str = "search.db";
pub(crate) const SETTINGS_NAME: &str = "claude-settings.json";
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

/// What the SessionStart output needs, read once at daemon start. A test State has none.
pub struct StartFacts {
    pub config: PathBuf,
    pub tz: Option<String>,
    pub home: Option<String>,
    pub identity: Option<String>,
    pub workspace: Option<String>,
}

impl StartFacts {
    /// Reads the four values once. `get` is the environment lookup.
    pub fn capture(config: &Path, get: impl Fn(&str) -> Option<String>) -> Self {
        Self {
            config: config.to_path_buf(),
            tz: get("TZ"),
            home: get("HOME"),
            identity: get(crate::hook_permission::start::IDENTITY_ENV),
            workspace: get(crate::agent_files::WORKSPACE_ENV),
        }
    }
}

/// Everything a connection handler reads.
pub struct State {
    pub(crate) start: Option<StartFacts>,
    tasks: Tasks,
    info: Info,
    search: Option<Search>,
    /// Set once by the Telegram thread when it starts. Empty means Telegram is not connected.
    photo: std::sync::OnceLock<crate::telegram_photo::PhotoWire>,
}

impl State {
    /// Gives the photo call its client. The first call wins.
    pub(crate) fn set_photo(&self, wire: crate::telegram_photo::PhotoWire) {
        let _ = self.photo.set(wire);
    }

    /// The use cases, for the Telegram handler.
    pub(crate) const fn tasks(&self) -> &Tasks {
        &self.tasks
    }

    pub fn new(tasks: Tasks, socket: &Path) -> Self {
        let info = Info {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            pid: std::process::id(),
            started_at: timefmt::now_rfc3339(),
            socket: socket.to_string_lossy().into_owned(),
        };
        Self { tasks, info, search: None, start: None, photo: std::sync::OnceLock::new() }
    }

    /// Sets the SessionStart facts. Only `run` calls this.
    #[must_use]
    pub fn with_start_facts(self, start: StartFacts) -> Self {
        Self { start: Some(start), ..self }
    }

    /// Turns on the search index methods.
    #[must_use]
    pub fn with_search(self, search: Search) -> Self {
        Self { search: Some(search), ..self }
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

mod dispatch;
mod drain;
#[cfg(test)]
mod tests;

pub use dispatch::{code_for, respond};

fn handle_connection(stream: &UnixStream, state: &State, inflight: &drain::Inflight) -> io::Result<()> {
    let until = Instant::now() + rpc::CONNECTION_DEADLINE;
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(CONN_TIMEOUT))?;
    stream.set_write_timeout(Some(CONN_TIMEOUT))?;
    let response = match rpc::read_frame(&mut BufReader::new(rpc::Deadline::new(stream, until))) {
        Ok(frame) => {
            let _held = inflight.enter();
            let response = respond(state, &frame);
            return (&*stream).write_all(&response.encode());
        }
        Err(FrameError::Empty) => return Ok(()),
        Err(FrameError::TooLarge) => Response::fail("", ErrorCode::MessageTooLarge, "message is larger than 1 MiB"),
        Err(FrameError::Io(e)) => return Err(e),
    };
    (&*stream).write_all(&response.encode())
}

/// Runs the deliveries a hook scheduled. The reply is written already. One short-lived thread per delivery.
///
/// A thread waits its settle time with no lock. A daemon stop during the wait claims nothing: the row stays queued.
fn deliver_later(state: &Arc<State>) {
    for scheduled in state.tasks.take_scheduled() {
        let state = Arc::clone(state);
        std::thread::spawn(move || {
            std::thread::sleep(scheduled.settle);
            state.tasks.deliver_scheduled(&scheduled);
        });
    }
}

fn serve(listener: &UnixListener, state: &Arc<State>, stop: &AtomicBool, inflight: &drain::Inflight) -> io::Result<()> {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => {
                let state = Arc::clone(state);
                let inflight = inflight.clone();
                std::thread::spawn(move || {
                    let _ = handle_connection(&stream, &state, &inflight);
                    drop(stream);
                    deliver_later(&state);
                });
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
    let tmux = tmuxconf::Managed::new(&dirs.config, exe, &settings.tmux_socket, |name| std::env::var_os(name));
    let tasks = Tasks::new(Box::new(store), Box::new(tmux), Box::new(SystemClock), Box::new(UuidSource), launch);
    // A missing or bad config turns the folder plan off. `doctor` reports the reason.
    let tasks = match folders::load(&dirs.config, std::env::var("HOME").ok().as_deref()) {
        folders::Loaded::Plan(r) => {
            let exists = Box::new(|p: &str| match fs::symlink_metadata(p) {
                Ok(_) => Ok(true),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(_) => Err(AppError::Runtime),
            });
            let home = std::env::var("HOME").ok();
            let always = folders::create_always(&dirs.config);
            let plan = FolderPlan::new(r.root, r.template, exists)
                .with_archive(folders::archive_dir(&dirs.config))
                .with_moves(folders::move_flags(&dirs.config), log_sink())
                .with_disk(Box::new(StdDisk::new(home)), always);
            tasks.with_folders(plan)
        }
        folders::Loaded::Absent | folders::Loaded::Off(_) => tasks,
    };
    // Imported tasks adopt their Go folder once at start. It reads the disk only and a failure adopts nothing.
    tasks.adopt_imported();
    Ok(tasks)
}

/// A log line sink on a copy of fd 2. The main thread holds the `stderr` lock for the whole run, so `io::stderr()` would deadlock here.
pub(crate) fn log_sink() -> lobstah_tasks::Log {
    use std::os::fd::AsFd;
    let file = io::stderr().as_fd().try_clone_to_owned().ok().map(fs::File::from);
    Box::new(move |line| {
        // no-mut: write_all needs &mut on the shared handle
        if let Some(mut f) = file.as_ref() {
            let _ = f.write_all(format!("{line}\n").as_bytes());
        }
    })
}

/// The search index in its own file. Turns are read through a second task database connection, so the hooks' connection is never held.
/// Documents come from the tasks root, if the config names one.
fn build_search(dirs: &Dirs) -> io::Result<Search> {
    let turns = SqliteStore::open(&dirs.state.join(DB_NAME)).map_err(io::Error::other)?;
    let index = SearchDb::open(&dirs.state.join(INDEX_NAME)).map_err(io::Error::other)?;
    let root = match folders::load(&dirs.config, std::env::var("HOME").ok().as_deref()) {
        folders::Loaded::Plan(r) => Some(r.root),
        folders::Loaded::Absent | folders::Loaded::Off(_) => None,
    };
    Ok(Search::new(Box::new(index), Box::new(turns), Box::new(StdDocs), Box::new(SystemClock), root))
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
    let telegram = crate::telegram_thread::prepare(dirs);
    let tasks = build_tasks(dirs, &socket, exe)?;
    let tasks = match &telegram {
        Some(t) => tasks.with_notifier(t.notifier()),
        None => tasks,
    };
    // One boot check, before the socket serves. It reads tmux and never starts or kills a session.
    tasks.reconcile_boot();
    // Search is a side feature. An index failure logs one fixed line and the daemon runs without it.
    let search = build_search(dirs)
        .map_err(|_| log_sink()("lobstah: search is not available: the index could not be opened"))
        .ok();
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
    let facts = StartFacts::capture(&dirs.config, |name| std::env::var(name).ok());
    let state = State::new(tasks, &socket).with_start_facts(facts);
    let state = Arc::new(match search {
        Some(s) => state.with_search(s),
        None => state,
    });
    let poll = telegram.map(|t| t.spawn(&stop, Arc::clone(&state))).unwrap_or_default();
    let inflight = drain::Inflight::default();
    let served = serve(&listener, &state, &stop, &inflight);
    stop.store(true, Ordering::Relaxed);
    // No new connection is accepted from here. Requests in flight finish, up to the limit.
    drop(listener);
    if !inflight.wait(drain::DRAIN_LIMIT) {
        log_sink()("lobstah: shutdown abandoned requests still in flight");
    }
    crate::telegram_thread::finish(poll);
    let removed = remove_socket(&socket);
    served?;
    removed?;
    Ok(())
}
