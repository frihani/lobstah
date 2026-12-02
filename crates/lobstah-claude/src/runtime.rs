//! The tmux-resident wrapper: it runs Claude as a child and reports how it ended.
//!
//! The daemon decides what a report changes. The wrapper never stops any process but its own child.

use std::process::{Child, Command, ExitCode, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};

use crate::hooks::{self, HookEnv};

/// Longest wait for one call to the daemon.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the child may take to end after a hangup, before the wrapper ends it.
const GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(50);
/// What the daemon is told when Claude cannot start.
const LAUNCH_FAILED: Report = Report { exit_code: 127, clean: false };

/// What `lobstah runtime` was asked to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub task_id: String,
    pub runtime_id: String,
    /// The program and its arguments. Never a shell string.
    pub argv: Vec<String>,
}

/// How the child ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    /// The exit status, or -1 when a signal ended the child.
    pub exit_code: i32,
    /// True only for status 0.
    pub clean: bool,
}

impl Report {
    fn of(status: Option<ExitStatus>) -> Self {
        status.map_or(Self { exit_code: -1, clean: false }, |s| Self {
            exit_code: s.code().unwrap_or(-1),
            clean: s.success(),
        })
    }
}

/// Ends the child through its handle: wait up to `grace`, then kill.
fn end_child(child: &mut Child, grace: Duration) -> Option<ExitStatus> {
    let until = Instant::now() + grace;
    while Instant::now() < until {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        thread::sleep(POLL);
    }
    let _ = child.kill();
    child.wait().ok()
}

/// Runs the program and waits for it. `stop` asks for it to end. `started` runs once the child exists.
pub fn supervise(argv: &[String], stop: &AtomicBool, grace: Duration, started: impl FnOnce()) -> Report {
    let Some((program, rest)) = argv.split_first() else { return LAUNCH_FAILED };
    let Ok(mut child) = Command::new(program).args(rest).spawn() else { return LAUNCH_FAILED }; // no-mut: wait and kill need &mut
    started();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if stop.load(Ordering::Relaxed) => break end_child(&mut child, grace),
            Ok(None) => thread::sleep(POLL),
            Err(_) => break end_child(&mut child, Duration::ZERO),
        }
    };
    Report::of(status)
}

/// Whether the wrapper reports the exit to the daemon. `stopped` is true after SIGHUP or SIGTERM.
///
/// When tmux ends the session, the daemon either asked for it and already saved the state it wants,
/// or the session was lost and the next attach or daemon start classifies it.
fn sends_exit_report(stopped: bool) -> bool {
    !stopped
}

/// The body of `lobstah runtime`. It exits 0 whatever happened and prints nothing.
///
/// `runtime.started` goes out after the child starts, so a slow daemon never delays Claude.
pub fn run(env: &HookEnv, launch: &Launch) -> ExitCode {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [SIGHUP, SIGTERM] {
        let _ = signal_hook::flag::register(signal, Arc::clone(&stop));
    }
    // Ctrl-C reaches Claude too. The wrapper ignores it and keeps waiting.
    let _ = signal_hook::flag::register(SIGINT, Arc::new(AtomicBool::new(false)));
    let socket = env.socket.clone().filter(|s| s.is_absolute());
    let tell = |method: &'static str, params: serde_json::Value| {
        if let Some(socket) = &socket {
            let _ = hooks::call_within(socket.clone(), method, params, CALL_TIMEOUT);
        }
    };
    let ids = json!({"task_id": launch.task_id, "runtime_id": launch.runtime_id});
    let report = supervise(&launch.argv, &stop, GRACE, || tell("runtime.started", ids.clone()));
    let exited = json!({
        "task_id": launch.task_id, "runtime_id": launch.runtime_id,
        "exit_code": report.exit_code, "clean": report.clean,
    });
    if sends_exit_report(stop.load(Ordering::Relaxed)) {
        tell("runtime.exited", exited);
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn status_zero_is_clean_and_other_status_is_not() {
        let go = AtomicBool::new(false);
        assert_eq!(supervise(&argv(&["/usr/bin/true"]), &go, GRACE, || {}), Report { exit_code: 0, clean: true });
        assert_eq!(supervise(&argv(&["/usr/bin/false"]), &go, GRACE, || {}), Report { exit_code: 1, clean: false });
    }

    #[test]
    fn a_program_that_cannot_start_reports_a_failed_launch() {
        let go = AtomicBool::new(false);
        assert_eq!(supervise(&argv(&["/no/such/program"]), &go, GRACE, || {}), LAUNCH_FAILED);
        assert_eq!(supervise(&[], &go, GRACE, || {}), LAUNCH_FAILED);
    }

    #[test]
    fn a_stop_request_ends_the_child_by_its_handle() {
        let stop = AtomicBool::new(true);
        let report = supervise(&argv(&["/bin/sleep", "30"]), &stop, Duration::from_millis(100), || {});
        assert_eq!(report, Report { exit_code: -1, clean: false });
    }

    #[test]
    fn an_exit_report_goes_out_only_when_the_child_ended_by_itself() {
        assert!(sends_exit_report(false));
        assert!(!sends_exit_report(true));
    }

    #[test]
    fn started_runs_once_after_the_child_exists() {
        let go = AtomicBool::new(false);
        let mut calls = 0; // no-mut: counts the call
        supervise(&argv(&["/usr/bin/true"]), &go, GRACE, || calls += 1);
        assert_eq!(calls, 1);
    }
}
