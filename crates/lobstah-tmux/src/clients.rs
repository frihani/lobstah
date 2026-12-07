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
    let spawned = Command::new(binary)
        .args(list_clients_args(socket, name))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = spawned.map_err(|_| AppError::Runtime)?; // no-mut: try_wait, kill and the pipe read need &mut
    let Some(status) = wait_for_exit(&mut child, LIMIT) else {
        return Err(AppError::Runtime);
    };
    let mut out = String::new(); // no-mut: read_to_string fills it
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_string(&mut out);
    }
    read_clients(status.success(), &out)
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
    fn a_missing_binary_is_an_error() {
        let name = SessionName::parse("lb-abc123-x").unwrap();
        assert_eq!(has_clients("/nonexistent/tmux", "s", &name), Err(AppError::Runtime));
    }
}
