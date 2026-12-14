//! The `daemon` command: run in the foreground, or start one in the background with `--detached`.

use std::error::Error;
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use clap::Args;

use crate::daemon::{self, DaemonError};
use crate::daemon_start::{self, Host, Plan, ProcessHost, Up};
use crate::output;
use crate::paths::Dirs;
use lobstah_claude::hooks::HookEnv;

#[derive(Args)]
pub struct DaemonArgs {
    /// Start the daemon in the background and wait until it answers. Exits 0 when one already runs
    #[arg(long)]
    detached: bool,
    /// Run in the foreground as the child of `--detached`. Exits 0 when a daemon already runs
    #[arg(long, hide = true)]
    background_child: bool,
}

/// Starts the background daemon and reports it.
///
/// # Errors
///
/// Fails as [`daemon_start::bring_up`] does.
pub fn detach(host: &impl Host, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let line = match daemon_start::bring_up(host, Plan::SpawnOnly, daemon_start::WAIT)? {
        Up::Already => "A daemon is already running.",
        Up::Started { .. } => "The daemon started.",
    };
    output::line(out, line)?;
    Ok(())
}

/// # Errors
///
/// Fails when the daemon cannot start or stops with an error.
pub fn run(args: &DaemonArgs, hook_env: &HookEnv, out: &mut impl Write) -> Result<ExitCode, Box<dyn Error>> {
    let exe = hook_env.exe.as_deref().ok_or("cannot resolve the path of this program")?;
    let dirs = Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir())?;
    if args.detached && !args.background_child {
        detach(&ProcessHost::new(&dirs, exe)?, out)?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.background_child {
        // The terminal may hang up after the start. The daemon keeps running.
        daemon_start::child_setup(
            || rustix::process::setsid().map(drop).map_err(std::io::Error::from),
            || signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::new(AtomicBool::new(false))).map(drop),
            |line| daemon::log_sink()(line),
        )?;
    }
    match daemon::run(&dirs, exe) {
        Err(DaemonError::AlreadyRunning) if args.detached || args.background_child => Ok(ExitCode::SUCCESS),
        Err(e) => Err(e.into()),
        Ok(()) => Ok(ExitCode::SUCCESS),
    }
}
