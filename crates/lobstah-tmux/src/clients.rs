//! The client query of the idle stop: is any terminal attached to a session. It only reads and has a time limit.

use crate::client::list_clients_args;
use crate::wait::wait_for_exit;
use lobstah_core::ids::SessionName;
use lobstah_tasks::AppError;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

/// Reads one `list-clients` result. Any failure is an error, because the caller must then skip, never stop.
pub(crate) fn read_clients(success: bool, stdout: &str) -> Result<bool, AppError> {
    if success { Ok(stdout.lines().any(|l| !l.trim().is_empty())) } else { Err(AppError::Runtime) }
}

/// Whether any client is attached to the session, active or not.
///
/// # Errors
///
/// Fails with [`AppError::Runtime`] when tmux cannot run, runs past the limit or fails.
pub(crate) fn has_clients(binary: &str, socket: &str, name: &SessionName) -> Result<bool, AppError> {
    let (success, out) = run(binary, list_clients_args(socket, name))?;
    read_clients(success, &out)
}

/// The arguments for `list-clients` that print each client's last input time in seconds. It only reads.
#[must_use]
pub fn activity_args(socket: &str, name: &SessionName) -> Vec<String> {
    crate::client::base(socket, &["list-clients", "-t", &format!("={name}:"), "-F", "#{client_activity}"])
}

/// The newest input time of the clients in one `list-clients` result. `None` when no client is attached,
/// the command failed or a line is not a number. `None` means not present: it never allows anything.
pub(crate) fn newest_activity(success: bool, stdout: &str) -> Option<i64> {
    if !success {
        return None;
    }
    let mut newest: Option<i64> = None; // no-mut: folded line by line
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        let at = line.trim().parse::<i64>().ok()?;
        newest = Some(newest.map_or(at, |n| n.max(at)));
    }
    newest
}

/// The newest input time in seconds of the terminals attached to the session. Any failure is `None`.
#[must_use]
pub fn client_activity(binary: &str, socket: &str, name: &SessionName) -> Option<i64> {
    let (success, out) = run(binary, activity_args(socket, name)).ok()?;
    newest_activity(success, &out)
}

/// Runs one read-only tmux command with a time limit. Gives whether it succeeded and what it printed.
fn run(binary: &str, args: Vec<String>) -> Result<(bool, String), AppError> {
    let spawned =
        Command::new(binary).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let mut child = spawned.map_err(|_| AppError::Runtime)?; // no-mut: try_wait, kill and the pipe read need &mut
    let Some(status) = wait_for_exit(&mut child, LIMIT) else {
        return Err(AppError::Runtime);
    };
    let mut out = String::new(); // no-mut: read_to_string fills it
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_string(&mut out);
    }
    Ok((status.success(), out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_line_means_attached_and_no_line_means_none() {
        assert_eq!(read_clients(true, "/dev/pts/3\n"), Ok(true));
        assert_eq!(read_clients(true, ""), Ok(false));
        assert_eq!(read_clients(true, "\n  \n"), Ok(false));
    }

    #[test]
    fn a_failed_query_is_an_error_not_none() {
        assert_eq!(read_clients(false, ""), Err(AppError::Runtime));
        assert_eq!(read_clients(false, "/dev/pts/3\n"), Err(AppError::Runtime));
    }

    #[test]
    fn the_newest_client_activity_wins() {
        assert_eq!(newest_activity(true, ""), None);
        assert_eq!(newest_activity(true, "\n  \n"), None);
        assert_eq!(newest_activity(true, "1700000000\n"), Some(1_700_000_000));
        assert_eq!(newest_activity(true, "100\n300\n200\n"), Some(300));
        assert_eq!(newest_activity(true, "100\n junk\n300\n"), None);
        assert_eq!(newest_activity(false, "100\n"), None);
    }

    #[test]
    fn the_activity_query_reads_only_and_a_missing_binary_is_none() {
        let name = SessionName::parse("lb-abc123-x").unwrap();
        assert_eq!(
            activity_args("s", &name),
            ["-L", "s", "list-clients", "-t", "=lb-abc123-x:", "-F", "#{client_activity}"]
        );
        assert_eq!(client_activity("/nonexistent/tmux", "s", &name), None);
    }

    #[test]
    fn a_missing_binary_is_an_error() {
        let name = SessionName::parse("lb-abc123-x").unwrap();
        assert_eq!(has_clients("/nonexistent/tmux", "s", &name), Err(AppError::Runtime));
    }
}
