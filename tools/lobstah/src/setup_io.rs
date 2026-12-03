//! The `setup` command, IO part: runs a service-manager command and writes files.
//!
//! The manager runs through the `Runner` trait, so unit tests never start a real one.

use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use crate::output;
use crate::setup::Cmd;

/// What a command did.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub code: Option<i32>,
    pub stderr: String,
}

/// Runs one service-manager command.
pub trait Runner {
    /// # Errors
    ///
    /// Fails when the program cannot start.
    fn run(&self, cmd: &Cmd) -> io::Result<Outcome>;
}

/// Starts the real program. Only the `setup` command uses it.
pub struct ProcessRunner;

impl Runner for ProcessRunner {
    fn run(&self, cmd: &Cmd) -> io::Result<Outcome> {
        let o = std::process::Command::new(&cmd.program).args(&cmd.args).stdin(Stdio::null()).output()?;
        Ok(Outcome { code: o.status.code(), stderr: String::from_utf8_lossy(&o.stderr).trim().to_owned() })
    }
}

/// A command failed. The exit code is `None` when a signal ended it.
#[derive(Debug)]
struct CmdFailed {
    cmd: String,
    code: Option<i32>,
    stderr: String,
}

impl std::fmt::Display for CmdFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.code.map_or_else(|| "a signal".to_owned(), |c| format!("exit {c}"));
        write!(f, "`{}` failed ({code}): {}", self.cmd, self.stderr)
    }
}

impl Error for CmdFailed {}

/// How many times a busy command is tried again after the first run.
pub const RETRIES: u32 = 5;

fn start(runner: &impl Runner, cmd: &Cmd) -> Result<Outcome, Box<dyn Error>> {
    Ok(runner.run(cmd).map_err(|e| format!("cannot run `{}`: {e}", cmd.program))?)
}

fn report(out: &mut impl Write, cmd: &Cmd, o: Outcome) -> Result<(), Box<dyn Error>> {
    match o.code {
        Some(0) => output::line(out, &format!("ran: {cmd}"))?,
        Some(c) if cmd.gone.contains(&c) => output::line(out, &format!("not loaded, ignored: {cmd}"))?,
        code => return Err(CmdFailed { cmd: cmd.to_string(), code, stderr: o.stderr }.into()),
    }
    Ok(())
}

pub fn run_cmd(out: &mut impl Write, runner: &impl Runner, cmd: &Cmd) -> Result<(), Box<dyn Error>> {
    let o = start(runner, cmd)?;
    report(out, cmd, o)
}

fn attempt(
    out: &mut impl Write,
    runner: &impl Runner,
    cmd: &Cmd,
    wait: Duration,
    n: u32,
) -> Result<(), Box<dyn Error>> {
    let o = start(runner, cmd)?;
    match o.code.filter(|c| cmd.busy.contains(c)) {
        Some(code) if n <= RETRIES => {
            let why = "the old job is still being released";
            output::line(out, &format!("retry {n} of {RETRIES}: {cmd} (exit {code}, {why})"))?;
            std::thread::sleep(wait);
            attempt(out, runner, cmd, wait, n + 1)
        }
        _ => report(out, cmd, o),
    }
}

/// Like `run_cmd`, but runs the command again after a `busy` exit code, up to `RETRIES` times.
pub fn run_load(out: &mut impl Write, runner: &impl Runner, cmd: &Cmd, wait: Duration) -> Result<(), Box<dyn Error>> {
    attempt(out, runner, cmd, wait, 1)
}

pub fn read_existing(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Writes `text` to a temp file in the same directory, then renames it over `path`. Mode 0644.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("service");
    let temp = dir.join(format!(".{name}.tmp{}", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o644).open(&temp)?; // no-mut: write_all needs &mut
        file.write_all(text.as_bytes())?;
        file.set_permissions(fs::Permissions::from_mode(0o644))?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub fn backup_path(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned(); // no-mut: push appends the suffix
    name.push(".bak");
    PathBuf::from(name)
}
