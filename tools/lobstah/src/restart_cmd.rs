//! `lobstah restart`: stop the daemon process, then start the installed build and wait for it.
//!
//! Only the daemon process stops. The code here has no way to reach tmux or a task: `Control` has no
//! such method. A managed Claude session lives in tmux and keeps running. The new daemon reconnects
//! to it at boot.

use std::error::Error;
use std::fmt;
use std::io::Write;
use std::time::Duration;

use serde_json::json;

use crate::daemon::Info;
use crate::daemon_start::{self, Host, Plan, ProcessHost, StartError};
use crate::output;
use crate::paths::Dirs;
use lobstah_claude::hooks::HookEnv;
use lobstah_rpc as rpc;
use rustix::io::Errno;
use rustix::process::{Pid, Signal};

/// Longest wait for the old daemon to exit, and again for the new one to answer.
pub const LIMIT: Duration = Duration::from_secs(15);

/// What sending the stop signal did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signalled {
    Sent,
    Gone,
    Denied,
    Failed(String),
}

/// A running daemon, as `daemon.ping` reports it.
pub type Ping = Info;

/// The daemon process, seen from `restart`. Nothing here kills a session.
pub trait Control: Host {
    /// The ping answer, or `None` when no daemon answers.
    fn ping(&self) -> Option<Ping>;
    /// Sends SIGTERM to the daemon process. The daemon then closes its socket and exits.
    fn terminate(&self, pid: u32) -> Signalled;
    /// True while the process exists.
    fn alive(&self, pid: u32) -> bool;
}

/// A failed restart.
#[derive(Debug)]
pub struct RestartError(String);

impl fmt::Display for RestartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for RestartError {}

fn fail(text: String) -> RestartError {
    RestartError(text)
}

/// Restarts the daemon. Prints `no daemon is running` and succeeds when none answers.
///
/// # Errors
///
/// Fails when the signal is refused, the old daemon does not exit in time, or the new one does not answer.
pub fn restart(c: &impl Control, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let Some(before) = c.ping() else {
        output::line(out, "no daemon is running, nothing to restart")?;
        return Ok(());
    };
    if before.pid <= 1 || before.pid == std::process::id() {
        return Err(fail(format!(
            "the daemon reports pid {}, which is not a daemon. Nothing was signalled",
            before.pid
        ))
        .into());
    }
    match c.terminate(before.pid) {
        Signalled::Sent | Signalled::Gone => {}
        Signalled::Denied => {
            let why = format!("pid {} belongs to another user, so it is not this user's daemon", before.pid);
            return Err(fail(why).into());
        }
        Signalled::Failed(e) => return Err(fail(format!("signal the daemon (pid {}): {e}", before.pid)).into()),
    }
    wait_exit(c, before.pid)?;
    daemon_start::bring_up(c, Plan::ServiceFirst, LIMIT).map_err(|e| come_back(&e))?;
    let after = c.ping().ok_or_else(|| fail("the daemon stopped answering after the restart".to_owned()))?;
    output::line(out, &report(&before, &after))?;
    Ok(())
}

fn come_back(e: &StartError) -> RestartError {
    match e {
        StartError::Timeout { .. } => fail(format!(
            "the daemon did not come back within {}s. Check `journalctl --user -u lobstah` or run `lobstah daemon` in a terminal to see why",
            LIMIT.as_secs()
        )),
        StartError::Spawn(_) => fail(e.to_string()),
    }
}

fn wait_exit(c: &impl Control, pid: u32) -> Result<(), RestartError> {
    let polls = LIMIT.as_millis() / daemon_start::POLL.as_millis();
    for _ in 0..polls {
        if !c.alive(pid) {
            return Ok(());
        }
        c.pause(daemon_start::POLL);
    }
    Err(fail(format!(
        "the daemon (pid {pid}) did not stop within {}s. It may still serve a request. Nothing was killed",
        LIMIT.as_secs()
    )))
}

fn report(before: &Ping, after: &Ping) -> String {
    if before.version == after.version {
        format!("daemon restarted: {} (pid {})", after.version, after.pid)
    } else {
        format!("daemon restarted: {} -> {} (pid {})", before.version, after.version, after.pid)
    }
}

impl Control for ProcessHost {
    fn ping(&self) -> Option<Ping> {
        let got = rpc::call_timeout(&self.socket, "daemon.ping", &json!({}), Duration::from_secs(1)).ok()?;
        serde_json::from_value(got).ok()
    }

    fn terminate(&self, pid: u32) -> Signalled {
        let Some(target) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
            return Signalled::Failed("not a valid process id".to_owned());
        };
        match rustix::process::kill_process(target, Signal::TERM) {
            Ok(()) => Signalled::Sent,
            Err(e) if e == Errno::SRCH => Signalled::Gone,
            Err(e) if e == Errno::PERM => Signalled::Denied,
            Err(e) => Signalled::Failed(e.to_string()),
        }
    }

    fn alive(&self, pid: u32) -> bool {
        let Some(target) = i32::try_from(pid).ok().and_then(Pid::from_raw) else {
            return false;
        };
        match rustix::process::test_kill_process(target) {
            Ok(()) => true,
            Err(e) => e != Errno::SRCH,
        }
    }
}

/// Runs the command on the real daemon.
///
/// # Errors
///
/// Fails as [`restart`] does.
pub fn run(hook_env: &HookEnv, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let exe = hook_env.exe.as_deref().ok_or("cannot resolve the path of this program")?;
    let dirs = Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir())?;
    restart(&ProcessHost::new(&dirs, exe)?, out)
}

#[cfg(test)]
mod tests;
