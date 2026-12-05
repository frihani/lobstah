//! The facts `doctor` reads from this machine. Reading is the only effect: nothing is written or started.

use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::daemon::{DB_NAME, SETTINGS_NAME, Settings};
use crate::doctor_service::Installed;
use crate::installed::{annotate, scan_dir};
use crate::paths::Dirs;
use crate::setup::{Inputs, Platform, Target};
use crate::setup_file::which;
use crate::tmuxconf;
use lobstah_rpc as rpc;

const PING_LIMIT: Duration = Duration::from_secs(5);

/// What a path is. The mode holds the permission bits only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Missing,
    Dir { mode: u32 },
    File { mode: u32 },
    Other,
}

/// A file: what it is and, for a regular file, its text. The text is checked and never printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    pub node: Node,
    pub text: Option<String>,
}

/// The result of one short program run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Run {
    NotRun,
    Out(String),
    Failed(String),
    Timeout,
}

/// A program looked up on PATH and its version run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    pub path: Option<PathBuf>,
    pub run: Run,
}

/// What the daemon socket gave back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ping {
    Answer(Option<String>),
    Down(String),
}

/// What `list-sessions` gave back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sessions {
    NotRun,
    Count(usize),
    Error(String),
}

/// A file path with its content, or the reason the path is unknown.
pub type Place = Result<(PathBuf, Doc), String>;

/// Every fact the checks use.
#[derive(Clone, Debug)]
pub struct Facts {
    pub exe: Option<PathBuf>,
    pub dirs: Result<Dirs, String>,
    pub config_env: Option<&'static str>,
    pub state_env: Option<&'static str>,
    pub config_node: Node,
    pub state_node: Node,
    pub tmux: Tool,
    pub claude: Tool,
    pub socket: Result<PathBuf, String>,
    pub ping: Ping,
    pub db: Node,
    pub tmux_socket: String,
    pub sessions: Sessions,
    pub settings: Place,
    pub tmux_conf: Place,
    pub service: Place,
    pub installed: Installed,
    pub first_on_path: Option<PathBuf>,
    pub config: crate::doctor_config::Fact,
}

pub fn stat(path: &Path) -> Node {
    match fs::metadata(path) {
        Err(_) => Node::Missing,
        Ok(m) if m.is_dir() => Node::Dir { mode: m.mode() & 0o777 },
        Ok(m) if m.is_file() => Node::File { mode: m.mode() & 0o777 },
        Ok(_) => Node::Other,
    }
}

fn read_doc(path: &Path) -> Doc {
    let node = stat(path);
    let text = if matches!(node, Node::File { .. }) { fs::read_to_string(path).ok() } else { None };
    Doc { node, text }
}

/// The longest a version or session probe may run.
pub const TOOL_LIMIT: Duration = Duration::from_secs(5);
/// The most output bytes kept from a probe.
const KEEP_BYTES: usize = 4096;
/// How long to wait for the pipes to close after the program exits.
const PIPE_GRACE: Duration = Duration::from_millis(500);

/// One pipe read on its own thread. It keeps the first `KEEP_BYTES` and drops the rest.
struct Drain {
    kept: Arc<Mutex<Vec<u8>>>,
    closed: mpsc::Receiver<()>,
}

impl Drain {
    fn start(pipe: Option<impl Read + Send + 'static>) -> Self {
        let kept = Arc::new(Mutex::new(Vec::new()));
        let (tx, closed) = mpsc::channel();
        let sink = Arc::clone(&kept);
        std::thread::spawn(move || {
            // no-mut: read needs &mut
            if let Some(mut pipe) = pipe {
                let mut chunk = [0_u8; 1024]; // no-mut: read needs &mut
                while let Ok(n @ 1..) = pipe.read(&mut chunk) {
                    let mut guard = sink.lock().unwrap_or_else(PoisonError::into_inner); // no-mut: extend needs &mut
                    let room = KEEP_BYTES.saturating_sub(guard.len());
                    guard.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
            let _ = tx.send(());
        });
        Self { kept, closed }
    }

    /// The text read so far. Waits until `end` for the pipe to close, as a grandchild may hold it open.
    fn text(&self, end: Instant) -> String {
        let _ = self.closed.recv_timeout(end.saturating_duration_since(Instant::now()));
        let bytes = self.kept.lock().map(|g| g.clone()).unwrap_or_default();
        String::from_utf8_lossy(&bytes).trim().to_owned()
    }
}

/// Runs `program` with a time limit. Stdin is closed. A program that outlives `limit` is killed.
///
/// The call returns soon after the program exits, even when a child it started keeps a pipe open.
pub fn run_limited(program: &Path, args: &[&str], limit: Duration) -> Run {
    let spawned =
        Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    // no-mut: try_wait, take and kill need &mut
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => return Run::Failed(e.to_string()),
    };
    let (out, err) = (Drain::start(child.stdout.take()), Drain::start(child.stderr.take()));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Run::Timeout;
            }
            Err(e) => return Run::Failed(e.to_string()),
        }
    };
    let end = Instant::now() + PIPE_GRACE.min(limit.saturating_sub(start.elapsed()));
    let (out, err) = (out.text(end), err.text(end));
    if status.success() { Run::Out(out) } else { Run::Failed(if err.is_empty() { out } else { err }) }
}

fn executable(path: PathBuf) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(&path).ok().filter(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).map(|_| path)
}

/// Finds `program` the way the daemon starts it: a value with a slash is a path, any other is a PATH name.
fn locate(program: &str, path_var: &OsString) -> Option<PathBuf> {
    if program.contains('/') {
        return executable(PathBuf::from(program));
    }
    which(program, path_var).map(|dir| dir.join(program))
}

fn tool(program: &str, path_var: &OsString) -> Tool {
    let path = locate(program, path_var);
    let run = path.as_deref().map_or(Run::NotRun, |p| run_limited(p, &[version_flag(program)], TOOL_LIMIT));
    Tool { path, run }
}

fn version_flag(program: &str) -> &'static str {
    if program.rsplit('/').next() == Some("tmux") { "-V" } else { "--version" }
}

fn ping(socket: &Path) -> Ping {
    let (tx, rx) = mpsc::channel();
    let socket = socket.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(rpc::call_timeout(&socket, "daemon.ping", &json!({}), PING_LIMIT));
    });
    match rx.recv_timeout(PING_LIMIT) {
        Ok(Ok(v)) => Ping::Answer(v["version"].as_str().map(str::to_owned)),
        Ok(Err(e)) => Ping::Down(e.to_string()),
        Err(_) => Ping::Down("no answer in time".to_owned()),
    }
}

/// Tmux words for "no server there". These are not faults.
fn no_server(stderr: &str) -> bool {
    stderr.contains("no server running")
        || stderr.contains("failed to connect to server")
        || (stderr.contains("error connecting to") && stderr.contains("No such file or directory"))
}

/// The socket file tmux would use for `-L <name>`. A missing file means no server, and asking tmux would create its directory.
fn tmux_socket_file(lookup: &impl Fn(&str) -> Option<OsString>, name: &str) -> PathBuf {
    let base = lookup("TMUX_TMPDIR").filter(|v| !v.is_empty()).map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    base.join(format!("tmux-{}", rustix::process::getuid().as_raw())).join(name)
}

fn sessions(tmux: &Tool, socket: &str, file: &Path) -> Sessions {
    let Some(path) = &tmux.path else {
        return Sessions::NotRun;
    };
    if fs::symlink_metadata(file).is_err() {
        return Sessions::Count(0);
    }
    match run_limited(path, &["-L", socket, "list-sessions"], TOOL_LIMIT) {
        Run::Out(text) => Sessions::Count(text.lines().filter(|l| !l.is_empty()).count()),
        Run::Failed(e) if no_server(&e) => Sessions::Count(0),
        Run::Failed(e) => Sessions::Error(e),
        Run::Timeout => Sessions::Error("no answer in time".to_owned()),
        Run::NotRun => Sessions::NotRun,
    }
}

fn env_name(lookup: &impl Fn(&str) -> Option<OsString>, names: &[&'static str]) -> Option<&'static str> {
    names.iter().copied().find(|n| lookup(n).is_some_and(|v| !v.is_empty()))
}

fn service_place(lookup: &impl Fn(&str) -> Option<OsString>, exe: Option<&Path>) -> (Place, Installed) {
    let uid = rustix::process::geteuid().as_raw();
    let place = Inputs::resolve(Platform::current(), exe, uid, lookup, |p| p.is_dir())
        .and_then(|inputs| Target::resolve(&inputs, None).map(|target| (inputs, target)))
        .map_err(|e| e.to_string())
        .map(|(inputs, target)| {
            let scanned = target.file.parent().map(|d| scan_dir(inputs.platform, d, exe)).unwrap_or_default();
            let found = annotate(&inputs, scanned);
            (target.file.clone(), read_doc(&target.file), Installed { named: inputs.label_env.is_some(), found })
        });
    match place {
        Ok((file, doc, installed)) => (Ok((file, doc)), installed),
        Err(why) => (Err(why), Installed::default()),
    }
}

/// Reads every fact. `exe` is the canonical path of the running binary.
pub fn gather(exe: Option<&Path>, lookup: impl Fn(&str) -> Option<OsString>) -> Facts {
    let dirs = Dirs::resolve(&lookup, |p| p.is_dir()).map_err(|e| e.to_string());
    let path_var = lookup("PATH").unwrap_or_default();
    let env_text = |n: &str| lookup(n).and_then(|v| v.into_string().ok());
    let settings = Settings::resolve(env_text);
    let tmux = tool("tmux", &path_var);
    let claude = tool(&settings.claude_path, &path_var);
    let socket = dirs.as_ref().map_err(Clone::clone).and_then(|d| d.socket().map_err(|e| e.to_string()));
    let ping = socket.as_ref().map_or_else(|e| Ping::Down(e.clone()), |s| ping(s));
    let in_dirs = |f: &dyn Fn(&Dirs) -> PathBuf| dirs.as_ref().map_or(Node::Missing, |d| stat(&f(d)));
    let place = |f: &dyn Fn(&Dirs) -> PathBuf| {
        dirs.as_ref().map_err(|_| "the config dir is unknown".to_owned()).map(|d| {
            let path = f(d);
            let doc = read_doc(&path);
            (path, doc)
        })
    };
    let (service, installed) = service_place(&lookup, exe);
    let first_on_path =
        which("lobstah", &path_var).map(|d| d.join("lobstah")).map(|p| fs::canonicalize(&p).unwrap_or(p));
    Facts {
        exe: exe.map(Path::to_path_buf),
        config_env: env_name(&lookup, &["LOBSTAH_CONFIG_DIR"]),
        state_env: env_name(&lookup, &["LOBSTAH_STATE_DIR", "XDG_STATE_HOME"]),
        config_node: in_dirs(&|d| d.config.clone()),
        state_node: in_dirs(&|d| d.state.clone()),
        sessions: sessions(&tmux, &settings.tmux_socket, &tmux_socket_file(&lookup, &settings.tmux_socket)),
        db: in_dirs(&|d| d.state.join(DB_NAME)),
        settings: place(&|d| d.config.join(SETTINGS_NAME)),
        tmux_conf: place(&|d| d.config.join(tmuxconf::FILE_NAME)),
        service,
        installed,
        tmux_socket: settings.tmux_socket,
        tmux,
        claude,
        socket,
        ping,
        first_on_path,
        config: crate::doctor_config::gather(&dirs, lookup("HOME").and_then(|h| h.into_string().ok()).as_deref()),
        dirs,
    }
}
