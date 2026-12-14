//! Reads the text of a session's pane with `capture-pane`. It only reads and has a time limit.

use crate::base;
use crate::wait::wait_for_exit;
use lobstah_core::ids::SessionName;
use lobstah_tasks::AppError;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

/// The arguments of `capture-pane`: print (`-p`) the visible text and `lines` of scrollback (`-S -<lines>`).
/// There is no `-e`, so the text holds no escape codes. The target is the exact session name, then `:`.
#[must_use]
pub fn capture_args(socket: &str, name: &SessionName, lines: u32) -> Vec<String> {
    base(socket, &["capture-pane", "-p", "-S", &format!("-{lines}"), "-t", &format!("={name}:")])
}

/// The pane text of the session. `None` when tmux finds no such session or no server.
///
/// # Errors
///
/// Fails with [`AppError::Runtime`] when tmux cannot start or runs past the time limit.
pub fn capture_pane(binary: &str, socket: &str, name: &SessionName, lines: u32) -> Result<Option<String>, AppError> {
    let spawned = Command::new(binary)
        .args(capture_args(socket, name, lines))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = spawned.map_err(|_| AppError::Runtime)?; // no-mut: try_wait, kill and the pipe read need &mut
    // A pane larger than the pipe buffer blocks tmux until someone reads, so read while waiting.
    let reader = child.stdout.take().map(|pipe| std::thread::spawn(move || drain(pipe)));
    let status = wait_for_exit(&mut child, LIMIT);
    // The pipe closes when tmux exits or is killed at the limit, so the join returns.
    let out = reader.and_then(|thread| thread.join().ok()).unwrap_or_default();
    let status = status.ok_or(AppError::Runtime)?;
    Ok(status.success().then(|| String::from_utf8_lossy(&out).into_owned()))
}

/// Reads the pipe to its end. A read error keeps what came before it.
// no-mut: read_to_end needs a mutable pipe
fn drain(mut pipe: impl Read) -> Vec<u8> {
    let mut out = Vec::new(); // no-mut: read_to_end fills it
    let _ = pipe.read_to_end(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_argv_reads_scrollback_of_the_exact_session_and_never_uses_escapes() {
        let name = SessionName::parse("lb-1-x").unwrap();
        let args = capture_args("sock", &name, 300);
        assert_eq!(args, ["-L", "sock", "capture-pane", "-p", "-S", "-300", "-t", "=lb-1-x:"]);
        assert!(!args.iter().any(|a| a == "-e"));
    }

    #[test]
    fn output_larger_than_a_pipe_buffer_is_read_in_full_and_does_not_stall() {
        // `yes` writes without end; `head` cuts it at 300 KiB, well over the 64 KiB pipe buffer.
        let started = std::time::Instant::now();
        let spawned = Command::new("sh")
            .args(["-c", "yes 0123456789abcdef | head -c 307200"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = spawned.unwrap(); // no-mut: try_wait and the pipe take need &mut
        let reader = child.stdout.take().map(|pipe| std::thread::spawn(move || drain(pipe)));
        let status = wait_for_exit(&mut child, LIMIT);
        let out = reader.and_then(|thread| thread.join().ok()).unwrap_or_default();
        assert!(status.is_some_and(|s| s.success()));
        assert_eq!(out.len(), 307_200);
        assert!(started.elapsed() < Duration::from_secs(4));
    }
}
