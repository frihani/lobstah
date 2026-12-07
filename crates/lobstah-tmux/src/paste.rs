//! Types one line into the pane of a session: `load-buffer`, `paste-buffer`, `send-keys Enter`.
//!
//! The text goes only through the standard input of `load-buffer -b <name> -`. It is never an argument,
//! so tmux cannot read it as a command, a format or a target. Every call has a time limit.

use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use lobstah_core::ids::SessionName;
use lobstah_tasks::{AppError, Key, PasteError};

use crate::base;
use crate::wait::wait_for_exit;

/// Time limit of one tmux call.
const CALL_LIMIT: Duration = Duration::from_secs(5);

/// Pause between the paste and the Enter of a text paste. Claude's terminal UI can read an Enter that follows a
/// bracketed paste at once as part of the paste. The text then sits in the input box unsent. Go sends it at once.
pub const PASTE_SETTLE: Duration = Duration::from_millis(300);

/// Longest line this layer sends, in bytes.
const MAX_LINE_BYTES: usize = 4096;

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A buffer name that no other call of this process, and no other process, uses.
pub(crate) fn buffer_name() -> String {
    format!("lobstah-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// The pane target: the exact session name, then `:`. The colon makes tmux read the name as a session, never as a pane or window.
fn target(name: &SessionName) -> String {
    format!("={name}:")
}

/// The arguments of `load-buffer`. The text is read from standard input (`-`).
pub fn load_buffer_args(socket: &str, buffer: &str) -> Vec<String> {
    base(socket, &["load-buffer", "-b", buffer, "-"])
}

/// The arguments of `paste-buffer`: bracketed paste (`-p`), the buffer deleted after the paste (`-d`).
pub fn paste_buffer_args(socket: &str, buffer: &str, name: &SessionName) -> Vec<String> {
    base(socket, &["paste-buffer", "-p", "-d", "-b", buffer, "-t", &target(name)])
}

/// The arguments of `paste-buffer` for a text with newlines: as `paste_buffer_args`, plus `-r` so that
/// tmux keeps each line feed and does not turn it into a carriage return.
pub fn paste_text_buffer_args(socket: &str, buffer: &str, name: &SessionName) -> Vec<String> {
    base(socket, &["paste-buffer", "-p", "-r", "-d", "-b", buffer, "-t", &target(name)])
}

/// The arguments of `send-keys` for the Enter key.
pub fn enter_args(socket: &str, name: &SessionName) -> Vec<String> {
    base(socket, &["send-keys", "-t", &target(name), "Enter"])
}

/// The arguments of `send-keys` for one named key. The key name is fixed by the enum.
pub fn key_args(socket: &str, name: &SessionName, key: Key) -> Vec<String> {
    let key_name = match key {
        Key::CtrlC => "C-c",
    };
    base(socket, &["send-keys", "-t", &target(name), key_name])
}

/// Presses one named key in the pane of the session `name`, within the call time limit.
///
/// # Errors
///
/// Fails with [`AppError::Runtime`] when tmux fails or runs past the time limit.
pub fn send_key(binary: &str, socket: &str, name: &SessionName, key: Key) -> Result<(), AppError> {
    if run(binary, &key_args(socket, name, key), None) { Ok(()) } else { Err(AppError::Runtime) }
}

/// The arguments of `delete-buffer`.
pub fn delete_buffer_args(socket: &str, buffer: &str) -> Vec<String> {
    base(socket, &["delete-buffer", "-b", buffer])
}

/// A line has no control character, no newline, no byte order mark and at most [`MAX_LINE_BYTES`] bytes.
pub fn line_ok(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_LINE_BYTES && !text.chars().any(|c| c.is_control() || c == '\u{feff}')
}

// no-mut: the shared wait needs &mut
fn wait(mut child: Child) -> bool {
    wait_for_exit(&mut child, CALL_LIMIT).is_some_and(|status| status.success())
}

fn run(binary: &str, args: &[String], input: Option<&str>) -> bool {
    let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
    let Ok(mut child) = // no-mut: stdin.take and kill need &mut
        Command::new(binary).args(args).stdin(stdin).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    else {
        return false;
    };
    // no-mut: write_all needs &mut; the pipe closes after it
    if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
        // no-mut: write_all needs &mut; the pipe closes after it
        if pipe.write_all(text.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    wait(child)
}

/// Types `text` and Enter into the active pane of the session `name`. A failed step deletes the buffer.
///
/// # Errors
///
/// Fails with [`AppError::InvalidInput`] for a line with a control character or a newline,
/// with [`AppError::Runtime`] when the load or paste step fails or runs past the time limit,
/// and with [`AppError::InvalidInput`] naming the unsent text when only the Enter step fails.
pub fn send_line(binary: &str, socket: &str, name: &SessionName, text: &str) -> Result<(), AppError> {
    if !line_ok(text) {
        return Err(AppError::InvalidInput("the line has a control character, a newline or is too long"));
    }
    let buffer = buffer_name();
    let pasted = run(binary, &load_buffer_args(socket, &buffer), Some(text))
        && run(binary, &paste_buffer_args(socket, &buffer, name), None);
    if !pasted {
        let _ = run(binary, &delete_buffer_args(socket, &buffer), None);
        return Err(AppError::Runtime);
    }
    enter_result(run(binary, &enter_args(socket, name), None))
}

/// One tmux call of a text paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Load,
    Paste,
    /// The pause between the paste and the Enter. Its result is ignored.
    Settle,
    Delete,
    Enter,
}

/// The paste flow over a runner of steps. A failure before the paste step sends nothing.
/// A failure of the paste step or the Enter step may have sent the text: tmux can finish a call after its client is killed.
fn paste_flow(text: &str, step: &dyn Fn(Step) -> bool) -> Result<(), PasteError> {
    if !lobstah_core::input::text_ok(text, usize::MAX) {
        return Err(PasteError::NothingSent(AppError::InvalidInput("the text is blank or has a control character")));
    }
    if !step(Step::Load) {
        let _ = step(Step::Delete);
        return Err(PasteError::NothingSent(AppError::Runtime));
    }
    if !step(Step::Paste) {
        let _ = step(Step::Delete);
        return Err(PasteError::MaybeSent);
    }
    let _ = step(Step::Settle);
    if step(Step::Enter) { Ok(()) } else { Err(PasteError::MaybeSent) }
}

/// Pastes `text` and Enter into the pane of the session `name`: `load-buffer` from standard input, then
/// `paste-buffer` with a unique buffer name that tmux deletes after the paste. Newlines and Unicode are kept.
/// A blank text or one with a control character other than LF and tab is refused before tmux runs.
/// A failed step deletes the buffer.
///
/// # Errors
///
/// Fails with [`PasteError::NothingSent`] for a refused text or a failed or timed-out `load-buffer`,
/// and with [`PasteError::MaybeSent`] when `paste-buffer` or the Enter step fails or runs past the time limit.
pub fn paste_text(binary: &str, socket: &str, name: &SessionName, text: &str) -> Result<(), PasteError> {
    let buffer = buffer_name();
    paste_flow(text, &|step| match step {
        Step::Load => run(binary, &load_buffer_args(socket, &buffer), Some(text)),
        Step::Paste => run(binary, &paste_text_buffer_args(socket, &buffer, name), None),
        Step::Settle => {
            std::thread::sleep(PASTE_SETTLE);
            true
        }
        Step::Delete => run(binary, &delete_buffer_args(socket, &buffer), None),
        Step::Enter => run(binary, &enter_args(socket, name), None),
    })
}

/// The Enter step after a good paste. A failure says the text sits unsent in the input box.
fn enter_result(entered: bool) -> Result<(), AppError> {
    if entered {
        Ok(())
    } else {
        Err(AppError::InvalidInput("the text was pasted but the Enter key failed; the text is in the input box"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> SessionName {
        SessionName::parse(text).unwrap()
    }

    #[test]
    fn the_four_lists_are_exact_and_the_text_is_in_none() {
        assert_eq!(load_buffer_args("s", "b1"), ["-L", "s", "load-buffer", "-b", "b1", "-"]);
        assert_eq!(
            paste_buffer_args("s", "b1", &name("lb-1-x")),
            ["-L", "s", "paste-buffer", "-p", "-d", "-b", "b1", "-t", "=lb-1-x:"]
        );
        assert_eq!(enter_args("s", &name("lb-1-x")), ["-L", "s", "send-keys", "-t", "=lb-1-x:", "Enter"]);
        assert_eq!(delete_buffer_args("s", "b1"), ["-L", "s", "delete-buffer", "-b", "b1"]);
    }

    #[test]
    fn every_list_starts_with_the_socket_and_none_kills_the_server() {
        let n = name("n");
        for list in [
            load_buffer_args("sock", "b"),
            paste_buffer_args("sock", "b", &n),
            enter_args("sock", &n),
            delete_buffer_args("sock", "b"),
        ] {
            assert_eq!(&list[..2], ["-L", "sock"]);
            assert!(!list.iter().any(|a| a.contains("kill-server")), "{list:?}");
        }
    }

    #[test]
    fn buffer_names_are_unique_and_plain() {
        let (a, b) = (buffer_name(), buffer_name());
        assert_ne!(a, b);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'), "{a}");
    }

    #[test]
    fn a_line_with_a_control_character_or_a_newline_is_refused_before_tmux_runs() {
        for bad in ["", "a\nb", "a\rb", "a\tb", "a\u{1b}b", "a\u{7f}b", "a\u{0}b", "\u{feff}a"] {
            assert!(!line_ok(bad), "{bad:?}");
            let got = send_line("/nonexistent/tmux", "s", &name("n"), bad);
            assert!(matches!(got, Err(AppError::InvalidInput(_))), "{bad:?}");
        }
        assert!(line_ok("echo \"a b\" | wc -l > $HOME/o; `x` \\"));
        assert!(!line_ok(&"a".repeat(MAX_LINE_BYTES + 1)));
    }

    #[test]
    fn a_failed_enter_after_a_paste_has_its_own_message() {
        assert_eq!(enter_result(true), Ok(()));
        let got = enter_result(false);
        assert!(
            matches!(got, Err(AppError::InvalidInput(why)) if why.contains("pasted") && why.contains("Enter key") && why.contains("input box"))
        );
    }

    #[test]
    fn the_key_list_is_exact_and_holds_the_fixed_name() {
        assert_eq!(key_args("s", &name("n"), Key::CtrlC), ["-L", "s", "send-keys", "-t", "=n:", "C-c"]);
    }

    #[test]
    fn a_missing_tmux_fails_the_key_with_a_runtime_error() {
        assert_eq!(send_key("/nonexistent/tmux", "s", &name("n"), Key::CtrlC), Err(AppError::Runtime));
    }

    #[test]
    fn the_text_paste_list_is_exact_and_keeps_line_feeds() {
        assert_eq!(
            paste_text_buffer_args("s", "b1", &name("lb-1-x")),
            ["-L", "s", "paste-buffer", "-p", "-r", "-d", "-b", "b1", "-t", "=lb-1-x:"]
        );
    }

    #[test]
    fn a_missing_tmux_sends_nothing_for_a_text_paste() {
        let got = paste_text("/nonexistent/tmux", "s", &name("n"), "a\nb");
        assert_eq!(got, Err(PasteError::NothingSent(AppError::Runtime)));
    }

    #[test]
    fn a_text_paste_refuses_a_control_character_before_tmux_runs() {
        for bad in ["a\u{1b}b", "x\u{1b}[201~y", "a\rb", "a\u{0}b", "  "] {
            let got = paste_text("/nonexistent/tmux", "s", &name("n"), bad);
            assert!(matches!(got, Err(PasteError::NothingSent(AppError::InvalidInput(_)))), "{bad:?}");
        }
    }

    /// Runs the flow with the given steps failing. Returns the result and the steps called.
    fn flow(text: &str, failing: &[Step]) -> (Result<(), PasteError>, Vec<Step>) {
        let calls = std::cell::RefCell::new(Vec::new());
        let got = paste_flow(text, &|step| {
            calls.borrow_mut().push(step);
            !failing.contains(&step)
        });
        (got, calls.into_inner())
    }

    #[test]
    fn a_failed_load_sends_nothing_and_never_pastes() {
        let (got, calls) = flow("a", &[Step::Load]);
        assert_eq!(got, Err(PasteError::NothingSent(AppError::Runtime)));
        assert_eq!(calls, [Step::Load, Step::Delete]);
    }

    #[test]
    fn a_failed_or_timed_out_paste_may_have_sent_and_deletes_the_buffer() {
        let (got, calls) = flow("a", &[Step::Paste]);
        assert_eq!(got, Err(PasteError::MaybeSent));
        assert_eq!(calls, [Step::Load, Step::Paste, Step::Delete]);
    }

    #[test]
    fn a_failed_enter_may_have_sent() {
        let (got, calls) = flow("a", &[Step::Enter]);
        assert_eq!(got, Err(PasteError::MaybeSent));
        assert_eq!(calls, [Step::Load, Step::Paste, Step::Settle, Step::Enter]);
    }

    #[test]
    fn a_good_flow_runs_load_paste_settle_enter() {
        let (got, calls) = flow("a", &[]);
        assert_eq!(got, Ok(()));
        assert_eq!(calls, [Step::Load, Step::Paste, Step::Settle, Step::Enter]);
        assert_eq!(PASTE_SETTLE, Duration::from_millis(300));
    }

    #[test]
    fn a_refused_text_sends_nothing_and_runs_no_step() {
        let (got, calls) = flow("  ", &[]);
        assert!(matches!(got, Err(PasteError::NothingSent(AppError::InvalidInput(_)))));
        assert!(calls.is_empty());
    }

    #[test]
    fn a_missing_tmux_fails_with_a_runtime_error() {
        assert_eq!(send_line("/nonexistent/tmux", "s", &name("n"), "ls"), Err(AppError::Runtime));
    }
}
