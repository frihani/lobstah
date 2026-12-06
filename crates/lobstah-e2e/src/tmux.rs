use crate::error::{HarnessError, refuse};
use crate::sandbox::{Output, Sandbox};
use std::path::{Component, Path};
use std::process::{Command, Stdio};

/// The only tmux subcommands the harness runs.
pub const TMUX_SUBCOMMANDS: [&str; 8] = [
    "list-sessions",
    "has-session",
    "capture-pane",
    "kill-server",
    "kill-session",
    "show-options",
    "list-keys",
    "list-buffers",
];

/// The one `list-sessions` format besides none: the daemon's own tagged list.
pub const TAGGED_FORMAT: &str = "#{session_name}|#{@lobstah_runtime_id}|#{@lobstah_task_id}";

/// Why `tmux_check` refused a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TmuxRefusal {
    BadName,
    OutsideSandbox,
    Empty,
    UnknownSubcommand,
    BadArguments,
    BadTarget,
}

impl std::fmt::Display for TmuxRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BadName => "tmux socket name must start with acc- and name a sandbox",
            Self::OutsideSandbox => "TMUX_TMPDIR and the tmux binary must sit inside the sandbox",
            Self::Empty => "tmux argument list is empty",
            Self::UnknownSubcommand => "tmux subcommand is not on the allowed list",
            Self::BadArguments => "tmux arguments are not allowed for this subcommand",
            Self::BadTarget => "tmux target has a character that is not allowed",
        })
    }
}

/// Every check, in order. Pure: no process and no filesystem.
pub fn tmux_check(name: &str, tmpdir: &Path, root: &Path, tmux_bin: &Path, args: &[&str]) -> Result<(), TmuxRefusal> {
    if !name.starts_with("acc-") || name.len() <= "acc-".len() {
        return Err(TmuxRefusal::BadName);
    }
    let inside = |p: &Path| p.starts_with(root) && !p.components().any(|c| c == Component::ParentDir);
    if !tmpdir.is_absolute() || !inside(tmpdir) || !inside(tmux_bin) {
        return Err(TmuxRefusal::OutsideSandbox);
    }
    let Some(sub) = args.first() else {
        return Err(TmuxRefusal::Empty);
    };
    if !TMUX_SUBCOMMANDS.contains(sub) {
        return Err(TmuxRefusal::UnknownSubcommand);
    }
    // No separate chain check: the grammar below takes no `;` or newline outside a target, and a target refuses both.
    args_allowed(args)
}

/// The one function that runs tmux. It runs `tmux_check` first and starts a process only if that passes.
pub fn tmux_run(
    name: &str,
    tmpdir: &Path,
    root: &Path,
    tmux_bin: &Path,
    args: &[&str],
) -> Result<Output, HarnessError> {
    if let Err(r) = tmux_check(name, tmpdir, root, tmux_bin, args) {
        return refuse(r.to_string());
    }
    let out = Command::new(tmux_bin)
        .env_clear()
        .env("TMUX_TMPDIR", tmpdir)
        .arg("-L")
        .arg(name)
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    Ok(Output {
        status: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// A session name the daemon makes: letters, digits, `-`, `_`, `.` and `:`, not starting with `-`.
fn target_ok(t: &str) -> bool {
    !t.is_empty() && !t.starts_with('-') && t.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c))
}

fn target(t: &str) -> Result<(), TmuxRefusal> {
    if target_ok(t) { Ok(()) } else { Err(TmuxRefusal::BadTarget) }
}

/// Check the whole argument list against what each subcommand may take.
fn args_allowed(args: &[&str]) -> Result<(), TmuxRefusal> {
    match args {
        ["list-sessions"] | ["kill-server"] | ["list-buffers", "-F", "#{buffer_name}"] => Ok(()),
        // Read-only: the name and the two tags the daemon sets at session creation.
        ["list-sessions", "-F", TAGGED_FORMAT] => Ok(()),
        // Read-only: global session options, global server options, and the prefix key table.
        ["show-options", "-g" | "-s"] | ["list-keys", "-T", "prefix"] => Ok(()),
        ["has-session", "-t", t]
        | ["kill-session", "-t", t]
        | ["capture-pane", "-t", t]
        | ["capture-pane", "-p", "-t", t] => target(t),
        ["capture-pane", "-t", t, "-p"] => target(t),
        _ => Err(TmuxRefusal::BadArguments),
    }
}

impl Sandbox {
    /// Run an allowed tmux subcommand on this sandbox's private server.
    pub fn tmux(&self, args: &[&str]) -> Result<Output, HarnessError> {
        let get = |k: &str| self.env.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str()).unwrap_or("");
        tmux_run(
            get("LOBSTAH_TMUX_SOCKET"),
            Path::new(get("TMUX_TMPDIR")),
            &self.root,
            &self.path_dir().join("tmux"),
            args,
        )
    }
}
