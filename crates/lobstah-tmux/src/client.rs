//! The tmux adapter. It builds argument lists as pure functions and runs `tmux` without a shell.
//!
//! Every list starts with `-L <socket>`, so it never touches another tmux server.

use std::process::{Command, Stdio};

use lobstah_core::ids::SessionName;
use lobstah_tasks::{AppError, SessionSpec, Tmux};

/// Runs tmux on one named server socket.
#[derive(Clone, Debug)]
pub struct TmuxClient {
    binary: String,
    socket: String,
    config: Option<String>,
}

impl TmuxClient {
    pub fn new(binary: &str, socket: &str) -> Self {
        Self { binary: binary.to_owned(), socket: socket.to_owned(), config: None }
    }

    /// Uses `path` as the options file of the dedicated server.
    ///
    /// `-f` makes a server that this call starts read only that file, so `~/.tmux.conf` is skipped.
    /// A server that already runs gets the file through `source-file` before the session starts.
    #[must_use]
    pub fn with_config(self, path: &str) -> Self {
        Self { config: Some(path.to_owned()), ..self }
    }

    fn run(&self, args: &[String]) -> Result<bool, AppError> {
        let status = Command::new(&self.binary)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| AppError::Runtime)?;
        Ok(status.success())
    }
}

/// What `has-session` prints when the session is gone, as tmux 3.6 words it (`strings` on the binary).
/// Each entry is a list of substrings that must all appear. Any other failure is a fault, not "gone".
pub(crate) const GONE: &[&[&str]] =
    &[&["can't find session"], &["no server running"], &["error connecting to", "(No such file or directory)"]];

/// Reads one `has-session` result. `Ok(false)` only when tmux says the session or server is missing.
fn read_has_session(success: bool, stderr: &str) -> Result<bool, AppError> {
    if success {
        Ok(true)
    } else if GONE.iter().any(|parts| parts.iter().all(|p| stderr.contains(p))) {
        Ok(false)
    } else {
        Err(AppError::Runtime)
    }
}

pub(crate) fn base(socket: &str, rest: &[&str]) -> Vec<String> {
    ["-L", socket].iter().chain(rest.iter()).map(|s| (*s).to_owned()).collect()
}

/// The tmux manual does not say whether `-c` expands formats, so a `#` is never passed.
fn check_cwd(cwd: &str) -> Result<(), AppError> {
    if cwd.contains('#') { Err(AppError::InvalidInput("`#` is not supported in the directory path")) } else { Ok(()) }
}

/// An `-e` entry. The name is `[A-Za-z0-9_]`. The value has no `#`, so format expansion cannot change it.
fn env_arg(key: &str, value: &str) -> Result<[String; 2], AppError> {
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || value.contains('#') {
        return Err(AppError::InvalidInput("an environment entry has a character tmux treats as special"));
    }
    Ok(["-e".to_owned(), format!("{key}={value}")])
}

/// The arguments for `new-session`. The command follows `--` as separate arguments.
///
/// # Errors
///
/// Fails with [`AppError::InvalidInput`] for an environment entry with a special character or a directory with `#`.
pub fn new_session_args(socket: &str, spec: &SessionSpec) -> Result<Vec<String>, AppError> {
    let env = spec.env.iter().map(|(k, v)| env_arg(k, v)).collect::<Result<Vec<_>, _>>()?;
    check_cwd(&spec.cwd)?;
    Ok(base(socket, &["new-session", "-d", "-s", spec.name.as_str(), "-c", &spec.cwd])
        .into_iter()
        .chain(env.into_iter().flatten())
        .chain(std::iter::once("--".to_owned()))
        .chain(spec.command.iter().cloned())
        .collect())
}

/// Like [`new_session_args`], and `-f <config>` right after the socket when a file is given.
///
/// tmux reads the file only when this command starts the server. It never reads `~/.tmux.conf` then.
///
/// # Errors
///
/// Fails like [`new_session_args`].
pub fn new_session_args_with(socket: &str, config: Option<&str>, spec: &SessionSpec) -> Result<Vec<String>, AppError> {
    let args = new_session_args(socket, spec)?;
    Ok(match config {
        Some(file) => args[..2]
            .iter()
            .cloned()
            .chain(["-f".to_owned(), file.to_owned()])
            .chain(args[2..].iter().cloned())
            .collect(),
        None => args,
    })
}

/// The arguments for `source-file`, which loads the options into a server that already runs.
pub fn source_file_args(socket: &str, config: &str) -> Vec<String> {
    base(socket, &["source-file", "--", config])
}

/// The arguments for `has-session`. The `=` prefix makes tmux match the exact name.
pub fn has_session_args(socket: &str, name: &SessionName) -> Vec<String> {
    base(socket, &["has-session", "-t", &format!("={name}")])
}

/// The arguments for `list-clients` on one session by exact name. The `:` makes the target a session. It only reads.
pub fn list_clients_args(socket: &str, name: &SessionName) -> Vec<String> {
    base(socket, &["list-clients", "-t", &format!("={name}:"), "-F", "#{client_name}"])
}

/// The arguments for `list-sessions`. It only reads.
pub fn list_sessions_args(socket: &str) -> Vec<String> {
    base(socket, &["list-sessions", "-F", "#{session_name}"])
}

/// Reads one `list-sessions` result. `Ok(false)` only when tmux says there is no server.
fn read_any_session(success: bool, stdout: &str, stderr: &str) -> Result<bool, AppError> {
    if success {
        Ok(!stdout.trim().is_empty())
    } else if GONE[1..].iter().any(|parts| parts.iter().all(|p| stderr.contains(p))) {
        Ok(false)
    } else {
        Err(AppError::Runtime)
    }
}

/// The arguments for `kill-session`, for one session by exact name.
pub fn kill_session_args(socket: &str, name: &SessionName) -> Vec<String> {
    base(socket, &["kill-session", "-t", &format!("={name}")])
}

impl TmuxClient {
    /// Whether any session exists on this socket. It runs `tmux -L <socket> list-sessions -F #{session_name}`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when tmux cannot run or fails for a reason other than "no server".
    pub fn any_session(&self) -> Result<bool, AppError> {
        let out = Command::new(&self.binary)
            .args(list_sessions_args(&self.socket))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .map_err(|_| AppError::Runtime)?;
        read_any_session(
            out.status.success(),
            &String::from_utf8_lossy(&out.stdout),
            &String::from_utf8_lossy(&out.stderr),
        )
    }
}

/// Reads one `source-file` result. A missing server is fine: the next `new-session -f` loads the file.
fn read_source_file(success: bool, stderr: &str) -> Result<(), AppError> {
    if success || GONE[1..].iter().any(|parts| parts.iter().all(|p| stderr.contains(p))) {
        Ok(())
    } else {
        Err(AppError::Runtime)
    }
}

impl TmuxClient {
    /// Loads the options file into a server that already runs. Without a file or a server it does nothing.
    ///
    /// Call it before `create_session`, so the first window of the new session gets the options too.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when tmux cannot run or rejects the file.
    pub fn apply_config(&self) -> Result<(), AppError> {
        let Some(config) = &self.config else { return Ok(()) };
        let out = Command::new(&self.binary)
            .args(source_file_args(&self.socket, config))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|_| AppError::Runtime)?;
        read_source_file(out.status.success(), &String::from_utf8_lossy(&out.stderr))
    }
}

impl Tmux for TmuxClient {
    fn create_session(&self, spec: &SessionSpec) -> Result<(), AppError> {
        let args = new_session_args_with(&self.socket, self.config.as_deref(), spec)?;
        if !self.run(&args)? {
            return Err(AppError::Runtime);
        }
        crate::list::tag_session(&self.socket, spec, |call| self.run(call));
        Ok(())
    }

    fn list_sessions(&self) -> Result<Vec<lobstah_tasks::LiveSession>, AppError> {
        crate::list::list_sessions(&self.binary, &self.socket)
    }

    fn has_session(&self, name: &SessionName) -> Result<bool, AppError> {
        let out = Command::new(&self.binary)
            .args(has_session_args(&self.socket, name))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|_| AppError::Runtime)?;
        read_has_session(out.status.success(), &String::from_utf8_lossy(&out.stderr))
    }

    fn kill_session(&self, name: &SessionName) -> Result<(), AppError> {
        if self.run(&kill_session_args(&self.socket, name))? { Ok(()) } else { Err(AppError::Runtime) }
    }

    fn send_line(&self, name: &SessionName, text: &str) -> Result<(), AppError> {
        crate::paste::send_line(&self.binary, &self.socket, name, text)
    }

    fn paste_text(&self, name: &SessionName, text: &str) -> Result<(), lobstah_tasks::PasteError> {
        crate::paste::paste_text(&self.binary, &self.socket, name, text)
    }

    fn send_key(&self, name: &SessionName, key: lobstah_tasks::Key) -> Result<(), AppError> {
        crate::paste::send_key(&self.binary, &self.socket, name, key)
    }

    fn capture_pane(&self, name: &SessionName, lines: u32) -> Result<Option<String>, AppError> {
        crate::capture::capture_pane(&self.binary, &self.socket, name, lines)
    }
}

impl lobstah_tasks::ClientProbe for TmuxClient {
    fn has_clients(&self, name: &SessionName) -> Result<bool, AppError> {
        crate::clients::has_clients(&self.binary, &self.socket, name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_clients_matches_the_exact_session() {
        assert_eq!(
            list_clients_args("s", &name("n")),
            ["-L", "s", "list-clients", "-t", "=n:", "-F", "#{client_name}"]
        );
    }

    fn name(text: &str) -> SessionName {
        SessionName::parse(text).unwrap()
    }

    fn spec() -> SessionSpec {
        SessionSpec {
            name: name("lb-abc123-x"),
            cwd: "/w/x".to_owned(),
            env: vec![("A".to_owned(), "1".to_owned()), ("B".to_owned(), "two words".to_owned())],
            command: vec!["/bin/claude".to_owned(), "--session-id".to_owned(), "u".to_owned()],
        }
    }

    #[test]
    fn has_session_gone_only_for_the_messages_tmux_uses() {
        for gone in [
            "can't find session: lb-1-x",
            "no server running on /tmp/tmux-1000/lobstah",
            "error connecting to /tmp/tmux-1000/lobstah (No such file or directory)",
        ] {
            assert_eq!(read_has_session(false, gone), Ok(false), "{gone}");
        }
    }

    #[test]
    fn list_sessions_reads_only_no_server_as_none() {
        assert_eq!(read_any_session(true, "lb-1-x\n", ""), Ok(true));
        assert_eq!(read_any_session(true, "", ""), Ok(false));
        assert_eq!(read_any_session(false, "", "no server running on /tmp/tmux-1000/lobstah"), Ok(false));
        assert_eq!(read_any_session(false, "", "error connecting to /x (No such file or directory)"), Ok(false));
        assert_eq!(read_any_session(false, "", "can't find session: x"), Err(AppError::Runtime));
        assert_eq!(read_any_session(false, "", "protocol version mismatch"), Err(AppError::Runtime));
    }

    #[test]
    fn list_sessions_args_use_the_socket() {
        assert_eq!(list_sessions_args("s"), ["-L", "s", "list-sessions", "-F", "#{session_name}"]);
    }

    #[test]
    fn has_session_exit_zero_is_true() {
        assert_eq!(read_has_session(true, ""), Ok(true));
    }

    #[test]
    fn has_session_unknown_failures_are_errors() {
        for fault in [
            "protocol version mismatch (client 8, server 7)",
            "permission denied",
            "error connecting to /s (Permission denied)",
            "",
        ] {
            assert_eq!(read_has_session(false, fault), Err(AppError::Runtime), "{fault}");
        }
    }

    #[test]
    fn new_session_args_are_an_exact_vector() {
        let want = [
            "-L",
            "sock",
            "new-session",
            "-d",
            "-s",
            "lb-abc123-x",
            "-c",
            "/w/x",
            "-e",
            "A=1",
            "-e",
            "B=two words",
            "--",
            "/bin/claude",
            "--session-id",
            "u",
        ];
        assert_eq!(new_session_args("sock", &spec()).unwrap(), want);
    }

    #[test]
    fn has_and_kill_match_the_exact_name() {
        assert_eq!(has_session_args("s", &name("n")), ["-L", "s", "has-session", "-t", "=n"]);
        assert_eq!(kill_session_args("s", &name("n")), ["-L", "s", "kill-session", "-t", "=n"]);
    }

    fn cwd_arg(cwd: &str) -> Result<String, AppError> {
        let spec = SessionSpec { cwd: cwd.to_owned(), ..spec() };
        let args = new_session_args("sock", &spec)?;
        let at = args.iter().position(|a| a == "-c").unwrap();
        Ok(args[at + 1].clone())
    }

    #[test]
    fn the_directory_is_passed_unchanged_and_a_hash_is_refused() {
        assert_eq!(cwd_arg("/w/plain"), Ok("/w/plain".to_owned()));
        assert_eq!(cwd_arg(" /w/ sp "), Ok(" /w/ sp ".to_owned()));
        for cwd in ["/w/a#(x)", "/w/a##b", "/w/#"] {
            assert!(matches!(cwd_arg(cwd), Err(AppError::InvalidInput(_))), "{cwd}");
        }
    }

    #[test]
    fn special_session_names_cannot_be_made() {
        for bad in ["a#b", "a.b", "a:b", "#(x)", "", "a b"] {
            assert!(SessionName::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn env_values_with_hash_and_odd_names_are_refused() {
        for (k, v) in [("A", "/run/#S/x.sock"), ("A#", "1"), ("", "1"), ("A=B", "1")] {
            let spec = SessionSpec { env: vec![(k.to_owned(), v.to_owned())], ..spec() };
            assert!(new_session_args("s", &spec).is_err(), "{k}={v}");
        }
    }

    #[test]
    fn every_list_starts_with_the_socket_and_none_kills_the_server() {
        let lists = [
            new_session_args("sock", &spec()).unwrap(),
            has_session_args("sock", &name("n")),
            kill_session_args("sock", &name("n")),
        ];
        for list in lists {
            assert_eq!(&list[..2], ["-L", "sock"]);
            assert!(!list.iter().any(|a| a.contains("kill-server")), "{list:?}");
        }
    }

    #[test]
    fn the_config_goes_after_the_socket_and_before_the_command() {
        let with = new_session_args_with("sock", Some("/c/tmux.conf"), &spec()).unwrap();
        assert_eq!(with[..4], ["-L", "sock", "-f", "/c/tmux.conf"]);
        assert_eq!(with[4], "new-session");
        let plain = new_session_args("sock", &spec()).unwrap();
        assert_eq!(new_session_args_with("sock", None, &spec()).unwrap(), plain);
        let rest: Vec<String> = with[..2].iter().chain(&with[4..]).cloned().collect();
        assert_eq!(rest, plain);
    }

    #[test]
    fn source_file_uses_the_socket_and_never_kills_the_server() {
        let args = source_file_args("sock", "/c/tmux.conf");
        assert_eq!(args, ["-L", "sock", "source-file", "--", "/c/tmux.conf"]);
        assert!(!args.iter().any(|a| a.contains("kill-server")));
    }

    #[test]
    fn source_file_ignores_only_a_missing_server() {
        assert_eq!(read_source_file(true, ""), Ok(()));
        assert_eq!(read_source_file(false, "no server running on /tmp/tmux-1000/lobstah"), Ok(()));
        assert_eq!(read_source_file(false, "error connecting to /s (No such file or directory)"), Ok(()));
        for fault in ["/c/tmux.conf:3: unknown command: bad", "protocol version mismatch", ""] {
            assert_eq!(read_source_file(false, fault), Err(AppError::Runtime), "{fault}");
        }
    }

    #[test]
    fn without_a_config_apply_does_nothing() {
        assert_eq!(TmuxClient::new("/nonexistent/tmux", "s").apply_config(), Ok(()));
    }
}
