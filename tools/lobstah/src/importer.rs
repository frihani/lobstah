//! The `import` command: resolves the target directory and the tmux socket, runs the import and prints its report.

use std::error::Error;
use std::fmt;
use std::fs::{self, DirBuilder, File};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use lobstah_import::{Chat, Mode, OnInvalid, Options};
use lobstah_tmux::TmuxClient;
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;

use crate::daemon::{DaemonError, Lock, Settings, try_lock};
use crate::output;
use crate::paths::Dirs;

/// `--dry-run` as a mode.
pub fn mode(dry_run: bool) -> Mode {
    if dry_run { Mode::DryRun } else { Mode::Apply }
}

/// `--skip-invalid` as a choice.
pub fn on_invalid(skip: bool) -> OnInvalid {
    if skip { OnInvalid::Skip } else { OnInvalid::Abort }
}

/// `--no-chat` as a choice.
pub fn chat(no_chat: bool) -> Chat {
    if no_chat { Chat::Leave } else { Chat::Carry }
}

const LOCK_NAME: &str = "daemon.lock";

/// A daemon holds the lock of a state directory.
#[derive(Debug)]
struct DaemonRunning(PathBuf);

impl fmt::Display for DaemonRunning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a lobstah daemon is running on {}; stop it before the import", self.0.display())
    }
}

impl Error for DaemonRunning {}

/// The target lock. A flock lock file that another process may open is never unlinked, so nothing is removed.
struct Held {
    _lock: Lock,
}

fn lock_target(state: &Path) -> Result<Held, Box<dyn Error>> {
    DirBuilder::new().recursive(true).mode(0o700).create(state)?;
    match try_lock(&state.join(LOCK_NAME)) {
        Ok(lock) => Ok(Held { _lock: lock }),
        Err(DaemonError::AlreadyRunning) => Err(DaemonRunning(state.to_path_buf()).into()),
        Err(e) => Err(e.into()),
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

/// Refuses when a daemon holds the lock beside the source. A missing lock file is fine and is not created.
/// Returns the open file, which keeps its shared lock until it is dropped.
fn check_source_lock(from: &Path, state: &Path) -> Result<Option<File>, Box<dyn Error>> {
    let dir = match from.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    if same_dir(&dir, state) {
        return Ok(None);
    }
    let file = match File::open(dir.join(LOCK_NAME)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    match flock(&file, FlockOperation::NonBlockingLockShared) {
        Ok(()) => Ok(Some(file)),
        Err(e) if e == Errno::WOULDBLOCK => Err(DaemonRunning(dir).into()),
        Err(e) => Err(io::Error::from(e).into()),
    }
}

/// Runs the import into `dirs.state` and prints one line per fact.
///
/// # Errors
///
/// Fails with the refusal or error of the import, or when output cannot be written.
pub fn run(
    out: &mut impl Write,
    dirs: &Dirs,
    from: &Path,
    mode: Mode,
    on_invalid: OnInvalid,
    chat: Chat,
) -> Result<(), Box<dyn Error>> {
    let _held = lock_target(&dirs.state)?;
    let _source_lock = check_source_lock(from, &dirs.state)?;
    let socket = Settings::resolve(|n| std::env::var(n).ok()).tmux_socket;
    let tmux = TmuxClient::new("tmux", &socket);
    let opts = Options { from: from.to_path_buf(), state_dir: dirs.state.clone(), socket, mode, on_invalid };
    let report = lobstah_import::run_with(&opts, &tmux, chat)?;
    for line in report.lines() {
        output::line(out, &line)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_become_choices() {
        assert_eq!(mode(true), Mode::DryRun);
        assert_eq!(mode(false), Mode::Apply);
        assert_eq!(on_invalid(true), OnInvalid::Skip);
        assert_eq!(on_invalid(false), OnInvalid::Abort);
        assert_eq!(chat(true), Chat::Leave);
        assert_eq!(chat(false), Chat::Carry);
    }
}
