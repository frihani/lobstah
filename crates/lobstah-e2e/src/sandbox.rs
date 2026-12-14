use crate::error::{HarnessError, refuse};
use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The only environment variables a spawned process receives.
pub const ENV_KEYS: [&str; 16] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "LOBSTAH_CONFIG_DIR",
    "LOBSTAH_STATE_DIR",
    "LOBSTAH_WORKSPACE_ROOT",
    "LOBSTAH_TASKS_ROOT",
    "LOBSTAH_TELEGRAM_TOKEN_FILE",
    "LOBSTAH_TELEGRAM_API_BASE",
    "LOBSTAH_TELEGRAM_ENABLED",
    "LOBSTAH_TMUX_SOCKET",
    "TMUX_TMPDIR",
    "TMPDIR",
    "LOBSTAH_CLAUDE_PATH",
    "LOBSTAH_NO_AUTOSTART",
    "PATH",
];

/// Subcommands the harness never runs.
pub const FORBIDDEN_SUBCOMMANDS: [&str; 6] = ["setup", "restart", "doctor", "lead", "run", "ensure"];

/// Longest socket path the harness accepts, in bytes.
pub const MAX_SOCKET_BYTES: usize = 100;

/// The Bot API base. The default is a closed loopback port, so no daemon here reaches the real service.
/// A test that needs the fake replaces it. The binary itself refuses a non-loopback value.
pub const TELEGRAM_API_BASE_KEY: &str = "LOBSTAH_TELEGRAM_API_BASE";
/// The default value of `TELEGRAM_API_BASE_KEY`: a loopback literal with a port that nothing listens on.
pub const CLOSED_API_BASE: &str = "http://127.0.0.1:9";
/// An optional key. A test sets it to shorten the first backoff step of the poll thread, in milliseconds.
pub const TELEGRAM_BACKOFF_KEY: &str = "LOBSTAH_TELEGRAM_BACKOFF_MS";
/// An optional key. A test sets it to shorten the expiry of a permission card, in milliseconds.
pub const PERMISSION_EXPIRY_KEY: &str = "LOBSTAH_TELEGRAM_PERMISSION_EXPIRY_MS";
/// An optional key. A test sets it to shorten the `/start` window of `setup`, in milliseconds.
pub const SETUP_WINDOW_KEY: &str = "LOBSTAH_SETUP_WINDOW_MS";
/// An optional key. A test sets it to `1` so `setup` counts a file on stdin as a terminal.
pub const SETUP_TTY_KEY: &str = "LOBSTAH_SETUP_ASSUME_TTY";
const NON_PATH_KEYS: [&str; 8] = [
    SETUP_WINDOW_KEY,
    SETUP_TTY_KEY,
    "LOBSTAH_TELEGRAM_ENABLED",
    "LOBSTAH_TMUX_SOCKET",
    "LOBSTAH_NO_AUTOSTART",
    TELEGRAM_API_BASE_KEY,
    TELEGRAM_BACKOFF_KEY,
    PERMISSION_EXPIRY_KEY,
];
const CLI_TIMEOUT: Duration = Duration::from_secs(20);

/// Result of one CLI run.
#[derive(Debug)]
pub struct Output {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// A fresh temp directory tree plus the isolated environment for one daemon.
#[derive(Debug)]
pub struct Sandbox {
    pub(crate) root: PathBuf,
    pub(crate) bin: PathBuf,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) socket: PathBuf,
    pub(crate) ready: AtomicBool,
    pub(crate) next_id: AtomicU64,
    files: AtomicUsize,
}

impl Sandbox {
    /// Create a sandbox under `base`. The real home comes from the caller's `HOME`.
    pub fn create(base: &Path, bin: &Path) -> Result<Self, HarnessError> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let live = std::env::var_os("LOBSTAH_SOCKET").map(PathBuf::from);
        let Some(home) = home else {
            return refuse("caller HOME is not set, cannot tell the real home");
        };
        Self::create_with(base, bin, &home, live.as_deref())
    }

    /// Same as `create`, with the real home and the live socket given.
    pub fn create_with(
        base: &Path,
        bin: &Path,
        real_home: &Path,
        live_socket: Option<&Path>,
    ) -> Result<Self, HarnessError> {
        if !bin.is_absolute() {
            return refuse("the binary must be an absolute path");
        }
        let base = Self::plan_base(base, real_home)?;
        let missing: Vec<&Path> = base.ancestors().take_while(|a| a.symlink_metadata().is_err()).collect();
        let order: Vec<&Path> = missing.iter().rev().copied().collect();
        // create_dir fails on any existing entry, a planted symlink included, so nothing is made through one.
        // A race after this point is out of scope.
        let mut created: Vec<&Path> = Vec::new(); // no-mut: filled as each directory is made
        for dir in &order {
            match fs::create_dir(dir) {
                Ok(()) => created.push(dir),
                // A parallel creator won the race. A real directory is fine and is not ours to remove.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && is_real_dir(dir) => {}
                Err(e) => {
                    remove_created(&created);
                    return Err(e.into());
                }
            }
        }
        // A symlink placed in a missing part of the path shows up now.
        let checked =
            fs::canonicalize(&base).map_err(HarnessError::from).and_then(|c| check_base(&c, real_home).map(|()| c));
        let base = match checked {
            Ok(c) => c,
            Err(e) => {
                remove_created(&created);
                return Err(e);
            }
        };
        let root = base.join(unique_name());
        fs::create_dir(&root)?;
        if let Err(e) = build_root(&root) {
            // Do not leave a half-built root behind.
            let _ = fs::remove_dir_all(&root);
            return Err(e);
        }
        let sub = |n: &str| root.join(n);
        let tmux_name = format!("acc-{}", root.file_name().and_then(|n| n.to_str()).unwrap_or("x"));
        let p = |n: &str| sub(n).to_string_lossy().into_owned();
        let env: Vec<(String, String)> = [
            ("HOME", p("h")),
            ("XDG_CONFIG_HOME", p("c")),
            ("XDG_STATE_HOME", p("s")),
            ("LOBSTAH_CONFIG_DIR", p("c")),
            ("LOBSTAH_STATE_DIR", p("s")),
            ("LOBSTAH_WORKSPACE_ROOT", p("w")),
            ("LOBSTAH_TASKS_ROOT", p("k")),
            ("LOBSTAH_TELEGRAM_TOKEN_FILE", p("c/token")),
            ("LOBSTAH_TELEGRAM_API_BASE", CLOSED_API_BASE.to_owned()),
            ("LOBSTAH_TELEGRAM_ENABLED", "false".to_owned()),
            ("LOBSTAH_TMUX_SOCKET", tmux_name),
            ("TMUX_TMPDIR", p("t")),
            ("TMPDIR", p("t")),
            ("LOBSTAH_CLAUDE_PATH", p("c/claude")),
            ("LOBSTAH_NO_AUTOSTART", "1".to_owned()),
            ("PATH", p("p")),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let made = Self {
            socket: sub("s").join("lobstah.sock"),
            root: root.clone(),
            bin: bin.to_path_buf(),
            env,
            ready: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            files: AtomicUsize::new(0),
        };
        // On refusal `made` drops here and removes the fresh root.
        validate_env(&made.env, &root, real_home, live_socket)?;
        Ok(made)
    }

    /// Resolve `base` and check it against the refusal rules. Creates nothing.
    pub fn plan_base(base: &Path, real_home: &Path) -> Result<PathBuf, HarnessError> {
        if !base.is_absolute() || !real_home.is_absolute() {
            return refuse("base, binary and real home must be absolute paths");
        }
        let canonical = resolve(base)?;
        check_base(&canonical, real_home)?;
        Ok(canonical)
    }

    /// Replaces `LOBSTAH_TELEGRAM_API_BASE` in the environment of every process this sandbox spawns.
    #[must_use]
    pub fn with_telegram_api_base(self, base: &str) -> Self {
        let mut sb = self; // no-mut: one entry changes
        sb.env.retain(|(k, _)| k != TELEGRAM_API_BASE_KEY);
        sb.env.push((TELEGRAM_API_BASE_KEY.to_owned(), base.to_owned()));
        sb
    }

    /// Adds `LOBSTAH_TELEGRAM_BACKOFF_MS` to the environment of every process this sandbox spawns.
    #[must_use]
    pub fn with_telegram_backoff_ms(self, ms: u64) -> Self {
        let mut sb = self; // no-mut: the env list grows by one entry
        sb.env.push((TELEGRAM_BACKOFF_KEY.to_owned(), ms.to_string()));
        sb
    }

    /// Adds one variable to the environment of every process this sandbox spawns.
    #[must_use]
    pub fn with_env(self, key: &str, value: &str) -> Self {
        let mut sb = self; // no-mut: the env list grows by one entry
        sb.env.push((key.to_owned(), value.to_owned()));
        sb
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }

    pub fn path_dir(&self) -> PathBuf {
        self.root.join("p")
    }

    /// Run the CLI and wait up to 20 seconds. The daemon must be ready first.
    pub fn cli(&self, args: &[&str]) -> Result<Output, HarnessError> {
        self.cli_with(&self.bin, args)
    }

    /// Like `cli`, with another binary run in this sandbox. The `import` command needs no daemon.
    pub fn cli_with(&self, bin: &Path, args: &[&str]) -> Result<Output, HarnessError> {
        self.cli_input(bin, args, None)
    }

    /// Like `cli`, with `input` waiting on stdin as a file. That is not a terminal.
    pub fn cli_stdin(&self, args: &[&str], input: &str) -> Result<Output, HarnessError> {
        self.cli_input(&self.bin, args, Some(input))
    }

    fn cli_input(&self, bin: &Path, args: &[&str], input: Option<&str>) -> Result<Output, HarnessError> {
        check_forbidden(args)?;
        let first = args.first().copied().unwrap_or("");
        if !["daemon", "version", "import"].contains(&first) {
            if !self.ready.load(Ordering::SeqCst) {
                return refuse("not ready: no daemon has answered daemon.ping");
            }
            if self.rpc("daemon.ping", &serde_json::json!({})).is_err() {
                self.ready.store(false, Ordering::SeqCst);
                return refuse("not ready: the daemon no longer answers daemon.ping");
            }
        }
        let n = self.files.fetch_add(1, Ordering::SeqCst);
        let (op, ep) = (self.root.join(format!("out{n}")), self.root.join(format!("err{n}")));
        let stdin = match input {
            Some(text) => {
                let ip = self.root.join(format!("in{n}"));
                fs::write(&ip, text)?;
                Stdio::from(File::open(&ip)?)
            }
            None => Stdio::null(),
        };
        let child =
            self.spawn_with(bin, args, &[], stdin, Stdio::from(File::create(&op)?), Stdio::from(File::create(&ep)?))?;
        let status = wait_for(child, CLI_TIMEOUT)?;
        let text = |p: &Path| fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
        Ok(Output { status, stdout: text(&op)?, stderr: text(&ep)? })
    }

    pub(crate) fn log_files(&self, name: &str) -> Result<(File, File), HarnessError> {
        let n = self.files.fetch_add(1, Ordering::SeqCst);
        let mk = |s: &str| File::create(self.root.join(format!("{name}{n}.{s}")));
        Ok((mk("out")?, mk("err")?))
    }

    /// The one place a binary is started. `bin` is the binary under test or the original.
    /// Takes a stdin and the three hook variables, added for this one call.
    pub(crate) fn spawn_with(
        &self,
        bin: &Path,
        args: &[&str],
        extra: &[(&str, String)],
        stdin: Stdio,
        out: Stdio,
        err: Stdio,
    ) -> Result<Child, HarnessError> {
        const EXTRA_KEYS: [&str; 4] =
            ["LOBSTAH_SOCKET", "LOBSTAH_TASK_ID", "LOBSTAH_RUNTIME_ID", "LOBSTAH_IDLE_STOP_SECS"];
        for (k, v) in extra {
            if !EXTRA_KEYS.contains(k) {
                return refuse(format!("extra variable {k} is not allowed"));
            }
            if *k == "LOBSTAH_SOCKET" && Path::new(v) != self.socket {
                return refuse("LOBSTAH_SOCKET must be the sandbox socket");
            }
        }
        let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        validate_env(&self.env, &self.root, &real_home, None)?;
        check_forbidden(args)?;
        if !bin.is_absolute() {
            return refuse("the binary must be an absolute path");
        }
        Command::new(bin)
            .args(args)
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(extra.iter().map(|(k, v)| (k, v)))
            .current_dir(self.root.join("w"))
            .stdin(stdin)
            .stdout(out)
            .stderr(err)
            .spawn()
            .map_err(HarnessError::from)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // Only remove a directory this value created and validated.
        if self.root.join("h").is_dir() {
            if self.leftover() {
                // Keep the directory so the server can be found, and mark it.
                if let Some(base) = self.root.parent() {
                    let _ = File::create(base.join(format!("leftover-{}", unique_name())));
                }
                return;
            }
            // A fake claude may still write a log file while the directory goes, so retry.
            for _ in 0..20 {
                if fs::remove_dir_all(&self.root).is_ok() || !self.root.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

impl Sandbox {
    /// Stop the private tmux server. True if a server still answers, or if tmux could not be asked.
    pub fn leftover(&self) -> bool {
        for _ in 0..2 {
            // A refusal or a failure to start tmux is unknown, so it counts as a leftover.
            if self.tmux(&["kill-server"]).is_err() {
                return true;
            }
            match self.tmux(&["list-sessions"]) {
                Err(_) => return true,
                Ok(o) if o.status != Some(0) => return false,
                Ok(_) => {}
            }
        }
        true
    }
}

const LIVE_DIRS: [&str; 3] = [".lobstah", ".local/state/lobstah", ".config/lobstah"];

/// Every location a sandbox base must not be in or under.
pub fn forbidden_bases(real_home: &Path) -> Vec<PathBuf> {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let temp = [PathBuf::from("/tmp"), PathBuf::from("/var/tmp")];
    let fixed = ["/private/tmp", "/private/var/tmp"].map(PathBuf::from);
    let homes = [real_home.to_path_buf(), canon(real_home)];
    let live: Vec<PathBuf> = homes.iter().flat_map(|h| LIVE_DIRS.iter().map(move |d| h.join(d))).collect();
    let live_canon: Vec<PathBuf> = live.iter().map(|p| canon(p)).collect();
    temp.iter().cloned().chain(temp.iter().map(|p| canon(p))).chain(fixed).chain(live).chain(live_canon).collect()
}

/// Pure rule: refuse the filesystem root and anything in or under a forbidden path.
pub fn refuse_base(canonical: &Path, forbidden: &[PathBuf]) -> Result<(), HarnessError> {
    if canonical == Path::new("/") {
        return refuse("the sandbox base must not be the filesystem root");
    }
    if forbidden.iter().any(|f| canonical.starts_with(f)) {
        return refuse("the sandbox base must not be in or under a temp folder or a live lobstah directory");
    }
    Ok(())
}

fn check_base(canonical: &Path, real_home: &Path) -> Result<(), HarnessError> {
    let home = fs::canonicalize(real_home).unwrap_or_else(|_| real_home.to_path_buf());
    if canonical == home || canonical == real_home {
        return refuse("the sandbox base is the real home");
    }
    refuse_base(canonical, &forbidden_bases(real_home))
}

fn is_real_dir(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Remove the directories this call created, deepest first. `remove_dir` refuses a non-empty one.
fn remove_created(created: &[&Path]) {
    for dir in created.iter().rev() {
        let _ = fs::remove_dir(dir);
    }
}

fn build_root(root: &Path) -> Result<(), HarnessError> {
    for n in ["h", "c", "s", "t", "w", "k", "p"] {
        fs::create_dir(root.join(n))?;
    }
    for tool in ["tmux", "git"] {
        let real = find_tool(tool)?;
        symlink(real, root.join("p").join(tool))?;
    }
    Ok(())
}

/// Resolve symlinks in the longest existing part of `path`, then append the rest.
fn resolve(path: &Path) -> Result<PathBuf, HarnessError> {
    if path.components().any(|c| c == Component::ParentDir) {
        return refuse("the sandbox base must not contain ..");
    }
    let Some(existing) = path.ancestors().find(|a| a.symlink_metadata().is_ok()) else {
        return refuse("the sandbox base has no existing parent");
    };
    let rest = path.strip_prefix(existing).unwrap_or(Path::new(""));
    Ok(fs::canonicalize(existing)?.join(rest))
}

/// Refuse a forbidden subcommand anywhere in the arguments.
fn check_forbidden(args: &[&str]) -> Result<(), HarnessError> {
    match args.iter().find(|a| FORBIDDEN_SUBCOMMANDS.contains(a)) {
        Some(a) => refuse(format!("forbidden: the harness never runs {a}")),
        None => Ok(()),
    }
}

/// Wait for a child up to `limit`, then kill it.
pub(crate) fn wait_for(child: Child, limit: Duration) -> Result<Option<i32>, HarnessError> {
    let mut child = child; // no-mut: Child::try_wait needs &mut
    let start = Instant::now();
    loop {
        if let Some(st) = child.try_wait()? {
            return Ok(st.code());
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return refuse("a process timed out and was killed");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A short name, unique for the first 2^20 calls in one process.
pub fn unique_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mix = nanos ^ u128::from(std::process::id()).rotate_left(17);
    format!("{:05x}{:05x}", mix & 0xf_ffff, n & 0xf_ffff)
}

fn find_tool(name: &str) -> Result<PathBuf, HarnessError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // Fallbacks cover a PATH without Homebrew or the system directories.
    let fallback = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from);
    std::env::split_paths(&path)
        .chain(fallback)
        .map(|d| d.join(name))
        .find_map(|c| fs::canonicalize(&c).ok().filter(|r| r.is_file()))
        .map_or_else(|| refuse(format!("{name} not found on the caller PATH")), Ok)
}

/// Check an environment list against the isolation rules.
pub fn validate_env(
    env: &[(String, String)],
    root: &Path,
    real_home: &Path,
    live_socket: Option<&Path>,
) -> Result<(), HarnessError> {
    let get = |k: &str| env.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
    for key in ENV_KEYS {
        if get(key).is_none() {
            return refuse(format!("required override {key} is missing"));
        }
    }
    if let Some((k, _)) = env.iter().find(|(k, _)| {
        !ENV_KEYS.contains(&k.as_str())
            && k != TELEGRAM_BACKOFF_KEY
            && k != PERMISSION_EXPIRY_KEY
            && k != SETUP_WINDOW_KEY
            && k != SETUP_TTY_KEY
    }) {
        return refuse(format!("variable {k} is not on the allowlist"));
    }
    let home = real_home.to_string_lossy();
    let inside = |v: &str| {
        let p = Path::new(v);
        p.starts_with(root) && !p.components().any(|c| c == Component::ParentDir)
    };
    match get("LOBSTAH_TMUX_SOCKET") {
        Some(v) if v.starts_with("acc-") && v.len() > "acc-".len() => {}
        _ => return refuse("LOBSTAH_TMUX_SOCKET must start with acc- and name a sandbox, so never the live name"),
    }
    for (k, v) in env {
        if NON_PATH_KEYS.contains(&k.as_str()) {
            if !home.is_empty() && v.contains(home.as_ref()) {
                return refuse(format!("{k} holds the real home"));
            }
        } else if !v.split(':').all(inside) {
            return refuse(format!("{k}={v} is outside the sandbox root"));
        }
    }
    if get("LOBSTAH_TELEGRAM_ENABLED") != Some("false") {
        return refuse("Telegram must be disabled");
    }
    let state = get("LOBSTAH_STATE_DIR").unwrap_or_default();
    let socket = Path::new(state).join("lobstah.sock");
    if socket.as_os_str().len() > MAX_SOCKET_BYTES {
        return refuse("the socket path is longer than 100 bytes");
    }
    if live_socket.is_some_and(|l| l == socket) || socket.starts_with(real_home.join(".local/state/lobstah")) {
        return refuse("the socket path is the live socket");
    }
    Ok(())
}
