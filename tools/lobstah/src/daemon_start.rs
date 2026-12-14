//! Start the daemon in the background and wait until it answers.
//!
//! `daemon --detached`, auto-start and `restart` share this. The host (ping, service manager, spawn,
//! sleep) is a trait, so unit tests start no process and wait no time.

use std::error::Error;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;

use crate::output;
use crate::paths::Dirs;
use crate::setup::{Cmd, Platform};
use crate::setup_file::log_dir;
use crate::setup_io::{ProcessRunner, Runner};
use lobstah_claude::hooks::HookEnv;
use lobstah_rpc as rpc;

/// Longest wait for a new daemon to answer.
pub const WAIT: Duration = Duration::from_secs(5);
/// Time between two pings.
pub const POLL: Duration = Duration::from_millis(100);
/// Set to any non-empty value to turn auto-start off.
pub const OFF_ENV: &str = "LOBSTAH_NO_AUTOSTART";
const PING_LIMIT: Duration = Duration::from_secs(1);
const UNIT: &str = "lobstah.service";
const LABEL: &str = "com.lobstah.daemon";
/// Commands that start a daemon first. `find`, `maintain`, `doctor`, `hook`, `setup`, `import`, `run`,
/// `runtime`, `daemon`, `restart` and `version` do not, as in the Go build.
const WANTS_DAEMON: [&str; 20] = [
    "new",
    "lead",
    "list",
    "done",
    "reopen",
    "archive",
    "attach",
    "recover",
    "stop",
    "esc",
    "delete",
    "rename",
    "remind",
    "reminders",
    "unremind",
    "purge",
    "send-photo",
    "keep",
    "sync",
    "learn",
];

/// What a service-manager start did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServiceStart {
    /// The start command exited 0.
    pub started: bool,
    /// The unit is installed and enabled.
    pub installed: bool,
}

/// How to start a daemon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Ask the service manager first, then spawn.
    ServiceFirst,
    /// Spawn only.
    SpawnOnly,
}

/// What `bring_up` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Up {
    /// A daemon already answered. Nothing started.
    Already,
    /// A daemon was started and now answers.
    Started { installed: bool },
}

/// Why no daemon answered.
#[derive(Debug)]
pub enum StartError {
    Spawn(io::Error),
    Timeout { socket: String, limit: Duration },
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "could not start the Lobstah daemon: {e}"),
            Self::Timeout { socket, limit } => write!(
                f,
                "the Lobstah daemon did not answer on {socket} within {}s. Run `lobstah daemon` in another terminal to see why",
                limit.as_secs()
            ),
        }
    }
}

impl Error for StartError {}

/// The outside world of a start.
pub trait Host {
    /// True when the daemon answers a ping.
    fn reachable(&self) -> bool;
    /// Asks the service manager to start the daemon.
    fn start_service(&self) -> ServiceStart;
    /// Starts a detached daemon process. Does not wait for it.
    ///
    /// # Errors
    ///
    /// Fails when the process cannot start.
    fn spawn(&self) -> io::Result<()>;
    /// Waits `d`.
    fn pause(&self, d: Duration);
    /// The socket, for messages.
    fn socket(&self) -> String;
}

/// Starts a daemon when none answers, then waits up to `limit`. One attempt, never a loop.
///
/// # Errors
///
/// Fails when the spawn fails or no daemon answers in time.
pub fn bring_up(host: &impl Host, plan: Plan, limit: Duration) -> Result<Up, StartError> {
    if host.reachable() {
        return Ok(Up::Already);
    }
    let service = match plan {
        Plan::ServiceFirst => host.start_service(),
        Plan::SpawnOnly => ServiceStart::default(),
    };
    if !service.started {
        host.spawn().map_err(StartError::Spawn)?;
    }
    let polls = limit.as_millis() / POLL.as_millis();
    for _ in 0..polls {
        if host.reachable() {
            return Ok(Up::Started { installed: service.installed });
        }
        host.pause(POLL);
    }
    Err(StartError::Timeout { socket: host.socket(), limit })
}

/// Makes sure a daemon answers before a command runs. Prints a hint on `err` after a plain spawn.
///
/// # Errors
///
/// Fails as [`bring_up`] does, or when `err` cannot be written.
pub fn ensure(host: &impl Host, err: &mut impl Write) -> Result<(), Box<dyn Error>> {
    if let Up::Started { installed: false } = bring_up(host, Plan::ServiceFirst, WAIT)? {
        output::line(
            err,
            "lobstah: started a daemon for this session. Run `lobstah setup` to install it as a user service so it starts on login.",
        )?;
    }
    Ok(())
}

/// True when the command in `args` needs a daemon. A bare `lobstah` only prints help, so it needs none.
///
/// `args` is the list after the leading-flag rewrite, so `--no-attach` arrives as `new --no-attach`.
#[must_use]
pub fn wants_daemon(args: &[String], _interactive: bool) -> bool {
    match args.iter().find(|a| !a.starts_with('-')) {
        None => false,
        Some(name) => WANTS_DAEMON.contains(&name.as_str()),
    }
}

/// Starts a daemon before a command that needs one. Skips `OFF_ENV` and a `LOBSTAH_SOCKET` that is not the default socket.
///
/// # Errors
///
/// Fails as [`ensure`] does, or when the paths cannot be resolved.
pub fn ensure_for(
    args: &[String],
    interactive: bool,
    hook_env: &HookEnv,
    err: &mut impl Write,
) -> Result<(), Box<dyn Error>> {
    let off = std::env::var_os(OFF_ENV).is_some_and(|v| !v.is_empty());
    if off || !wants_daemon(args, interactive) {
        return Ok(());
    }
    // `main` always resolves the program path. Unit tests do not, so they never reach the spawn.
    let Some(exe) = hook_env.exe.as_deref() else { return Ok(()) };
    let resolved = Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir())
        .map_err(Box::<dyn Error>::from)
        .and_then(|dirs| Ok((dirs.socket()?, dirs)));
    let Some((default, dirs)) = resolved_or_skip(hook_env.socket.as_deref(), resolved)? else { return Ok(()) };
    if other_socket(hook_env.socket.as_deref(), &default) {
        return Ok(());
    }
    ensure(&ProcessHost::new(&dirs, exe)?, err)
}

/// A failed path resolve is fatal, unless the command has its own `LOBSTAH_SOCKET`. Then it is `None`: skip the start.
fn resolved_or_skip<T, E>(own_socket: Option<&Path>, resolved: Result<T, E>) -> Result<Option<T>, E> {
    match resolved {
        Err(_) if own_socket.is_some() => Ok(None),
        other => other.map(Some),
    }
}

/// The real host.
pub struct ProcessHost {
    pub(crate) socket: PathBuf,
    exe: PathBuf,
    logs: PathBuf,
}

impl ProcessHost {
    /// # Errors
    ///
    /// Fails when the socket path is not valid.
    pub fn new(dirs: &Dirs, exe: &Path) -> Result<Self, Box<dyn Error>> {
        Ok(Self { socket: dirs.socket()?, exe: exe.to_path_buf(), logs: log_dir(&dirs.state) })
    }
}

impl Host for ProcessHost {
    fn reachable(&self) -> bool {
        rpc::call_timeout(&self.socket, "daemon.ping", &json!({}), PING_LIMIT).is_ok()
    }

    fn start_service(&self) -> ServiceStart {
        service_start(&ProcessRunner, Platform::current(), rustix::process::getuid().as_raw())
    }

    fn spawn(&self) -> io::Result<()> {
        spawn_detached(&self.exe, &self.logs)
    }

    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }

    fn socket(&self) -> String {
        self.socket.display().to_string()
    }
}

fn cmd(program: &str, args: &[&str]) -> Cmd {
    Cmd { program: program.to_owned(), args: args.iter().map(|a| (*a).to_owned()).collect(), gone: &[], busy: &[] }
}

fn exits_zero(runner: &impl Runner, c: &Cmd) -> bool {
    runner.run(c).is_ok_and(|o| o.code == Some(0))
}

/// Checks that the user service is installed and enabled, then starts it.
pub fn service_start(runner: &impl Runner, platform: Platform, uid: u32) -> ServiceStart {
    let label = format!("gui/{uid}/{LABEL}");
    let (check, start) = match platform {
        Platform::Linux => {
            (cmd("systemctl", &["--user", "is-enabled", UNIT]), cmd("systemctl", &["--user", "start", UNIT]))
        }
        Platform::Macos => (cmd("launchctl", &["print", &label]), cmd("launchctl", &["kickstart", &label])),
    };
    if !exits_zero(runner, &check) {
        return ServiceStart::default();
    }
    ServiceStart { started: exits_zero(runner, &start), installed: true }
}

/// Opens `daemon.log` for append, mode 0600, creating the folder and the file.
///
/// # Errors
///
/// Fails when the folder or the file cannot be made.
pub fn open_log(dir: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(dir)?;
    OpenOptions::new().create(true).append(true).mode(0o600).open(dir.join("daemon.log"))
}

/// Runs `<exe> daemon --background-child` with no stdin and both outputs in the log.
///
/// The child makes itself a new session first (see [`child_setup`]), so a Ctrl-C or a hang-up sent
/// to the terminal does not reach it. It also ignores SIGHUP.
///
/// # Errors
///
/// Fails when the log or the process cannot start.
pub fn spawn_detached(exe: &Path, logs: &Path) -> io::Result<()> {
    let log = open_log(logs)?;
    Command::new(exe)
        .args(["daemon", "--background-child"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()
        .map(drop)
}

/// First steps of the `--background-child` process. A new session comes first, before anything else.
///
/// A failed `new_session` logs one line and the daemon continues.
///
/// # Errors
///
/// Fails when `ignore_hup` fails.
pub fn child_setup(
    new_session: impl FnOnce() -> io::Result<()>,
    ignore_hup: impl FnOnce() -> io::Result<()>,
    log: impl FnOnce(&str),
) -> io::Result<()> {
    if let Err(e) = new_session() {
        log(&format!("lobstah: could not start a new session: {e}"));
    }
    ignore_hup()
}

/// True when `LOBSTAH_SOCKET` names a socket other than this user's default one.
#[must_use]
pub fn other_socket(env_socket: Option<&Path>, default: &Path) -> bool {
    env_socket.is_some_and(|s| s != default)
}

#[cfg(test)]
mod tests;
