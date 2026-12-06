//! `list-sessions` with tags, and the tags set at creation.
//!
//! The tags are tmux user options on the session. tmux has no format variable for a session environment value,
//! so `-e LOBSTAH_TASK_ID=...` cannot be read back.
//! The separator is `|`: tmux prints a tab as an underscore or an escape when stdout is not a terminal. A session made before the tags existed lists with empty tags.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lobstah_core::ids::SessionName;
use lobstah_tasks::{AppError, LiveSession, SessionSpec};

use crate::client::{GONE, base};

const LIMIT: Duration = Duration::from_secs(5);
/// The user option that holds the task id.
pub const TASK_TAG: &str = "@lobstah_task_id";
/// The user option that holds the runtime id.
pub const RUNTIME_TAG: &str = "@lobstah_runtime_id";

/// The arguments for `list-sessions` with a name, a runtime tag and a task tag, split by `|`. It only reads.
pub fn list_tagged_args(socket: &str) -> Vec<String> {
    base(socket, &["list-sessions", "-F", "#{session_name}|#{@lobstah_runtime_id}|#{@lobstah_task_id}"])
}

/// The arguments for `set-option` of one tag. The `=` prefix and the colon name the exact session.
pub fn tag_args(socket: &str, name: &SessionName, tag: &str, value: &str) -> Vec<String> {
    base(socket, &["set-option", "-t", &format!("={name}:"), tag, value])
}

/// The tag calls for a new session: one per environment entry that names an id.
pub fn tag_calls(socket: &str, spec: &SessionSpec) -> Vec<Vec<String>> {
    [("LOBSTAH_TASK_ID", TASK_TAG), ("LOBSTAH_RUNTIME_ID", RUNTIME_TAG)]
        .iter()
        .filter_map(|(key, tag)| {
            let (_, value) = spec.env.iter().find(|(k, _)| k == key)?;
            Some(tag_args(socket, &spec.name, tag, value))
        })
        .collect()
}

/// Runs each tag call through `run`. A failed tag leaves an untagged session, which sync matches by name.
pub fn tag_session(socket: &str, spec: &SessionSpec, run: impl Fn(&[String]) -> Result<bool, AppError>) {
    for call in tag_calls(socket, spec) {
        let _ = run(&call);
    }
}

/// Reads the lines of one result. A line that does not split into three fields fails the whole read.
///
/// A skipped line would hide a live session, and sync would then call its task dead.
fn parse(stdout: &str) -> Result<Vec<LiveSession>, AppError> {
    let tag = |t: &str| (!t.is_empty()).then(|| t.to_owned());
    stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut parts = line.rsplitn(3, '|'); // no-mut: the iterator yields the three fields
            let (task, runtime, name) = (parts.next(), parts.next(), parts.next());
            match (task, runtime, name) {
                (Some(task), Some(runtime), Some(name)) if !name.is_empty() => {
                    Ok(LiveSession { name: name.to_owned(), runtime_id: tag(runtime), task_id: tag(task) })
                }
                _ => Err(AppError::Runtime),
            }
        })
        .collect()
}

/// Reads one `list-sessions` result. No server is an empty list. Any other failure is an error.
pub fn read_list(success: bool, stdout: &str, stderr: &str) -> Result<Vec<LiveSession>, AppError> {
    if success {
        parse(stdout)
    } else if GONE[1..].iter().any(|parts| parts.iter().all(|p| stderr.contains(p))) {
        Ok(Vec::new())
    } else {
        Err(AppError::Runtime)
    }
}

/// Runs `list-sessions` within the time limit.
///
/// # Errors
///
/// Fails with [`AppError::Runtime`] when tmux cannot run, runs past the limit or fails for another reason.
pub fn list_sessions(binary: &str, socket: &str) -> Result<Vec<LiveSession>, AppError> {
    let spawned = Command::new(binary)
        .args(list_tagged_args(socket))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    // no-mut: try_wait, kill and the pipe reads need &mut
    let mut child = spawned.map_err(|_| AppError::Runtime)?;
    let start = Instant::now(); // no-mut: the deadline is fixed
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::Runtime);
            }
        }
    };
    let (mut out, mut err) = (String::new(), String::new()); // no-mut: read_to_string fills them
    if let Some(mut pipe) = child.stdout.take() {
        let _ = pipe.read_to_string(&mut out);
    }
    // no-mut: reading moves the pipe position
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut err);
    }
    read_list(status.success(), &out, &err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(env: &[(&str, &str)]) -> SessionSpec {
        SessionSpec {
            name: SessionName::parse("lb-1-x").unwrap(),
            cwd: "/w".to_owned(),
            env: env.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect(),
            command: vec![],
        }
    }

    #[test]
    fn the_list_call_is_one_exact_vector_on_the_socket() {
        assert_eq!(
            list_tagged_args("s"),
            ["-L", "s", "list-sessions", "-F", "#{session_name}|#{@lobstah_runtime_id}|#{@lobstah_task_id}"]
        );
    }

    #[test]
    fn a_tag_call_names_the_exact_session() {
        let calls = tag_calls("s", &spec(&[("LOBSTAH_TASK_ID", "t1"), ("LOBSTAH_RUNTIME_ID", "r1"), ("X", "y")]));
        assert_eq!(calls[0], ["-L", "s", "set-option", "-t", "=lb-1-x:", "@lobstah_task_id", "t1"]);
        assert_eq!(calls[1], ["-L", "s", "set-option", "-t", "=lb-1-x:", "@lobstah_runtime_id", "r1"]);
        assert_eq!(calls.len(), 2);
        assert!(tag_calls("s", &spec(&[("X", "y")])).is_empty());
    }

    #[test]
    fn lines_read_as_name_and_tags_and_empty_tags_are_none() {
        let got = parse("lb-1-x|r1|t1\nlb-2-y||\n").unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[0],
            LiveSession { name: "lb-1-x".into(), runtime_id: Some("r1".into()), task_id: Some("t1".into()) }
        );
        assert_eq!(got[1], LiveSession { name: "lb-2-y".into(), runtime_id: None, task_id: None });
    }

    #[test]
    fn a_line_that_does_not_split_is_an_error_not_a_skip() {
        assert_eq!(parse("bad line\n"), Err(AppError::Runtime));
        assert_eq!(parse("lb-1-x_r1_t1\n"), Err(AppError::Runtime));
        assert_eq!(parse("a|b|c\nbad\n"), Err(AppError::Runtime));
        assert_eq!(parse(""), Ok(vec![]));
    }

    #[test]
    fn no_server_is_empty_and_other_failures_are_errors() {
        assert_eq!(read_list(false, "", "no server running on /x"), Ok(vec![]));
        assert_eq!(read_list(false, "", "error connecting to /x (No such file or directory)"), Ok(vec![]));
        assert_eq!(read_list(false, "", "protocol version mismatch"), Err(AppError::Runtime));
        assert_eq!(read_list(false, "", "can't find session: x"), Err(AppError::Runtime));
    }

    #[test]
    fn a_missing_binary_is_an_error() {
        assert_eq!(list_sessions("/nonexistent/tmux", "s"), Err(AppError::Runtime));
    }
}
