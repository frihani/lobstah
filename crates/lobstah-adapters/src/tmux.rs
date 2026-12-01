//! The tmux adapter. It builds argument lists as pure functions and runs `tmux` without a shell.
//!
//! Every list starts with `-L <socket>`, so it never touches another tmux server.

use std::process::{Command, Stdio};

use lobstah_app::{AppError, SessionSpec, Tmux};

/// Runs tmux on one named server socket.
#[derive(Clone, Debug)]
pub struct TmuxClient {
    binary: String,
    socket: String,
}

impl TmuxClient {
    pub fn new(binary: &str, socket: &str) -> Self {
        Self { binary: binary.to_owned(), socket: socket.to_owned() }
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

fn base(socket: &str, rest: &[&str]) -> Vec<String> {
    ["-L", socket].iter().chain(rest.iter()).map(|s| (*s).to_owned()).collect()
}

/// The tmux manual does not say whether `-c` expands formats, so a `#` is never passed.
fn check_cwd(cwd: &str) -> Result<(), AppError> {
    if cwd.contains('#') { Err(AppError::InvalidInput("`#` is not supported in the directory path")) } else { Ok(()) }
}

/// A session name is ASCII letters, digits and `-`. This keeps out `#`, `.` and `:`.
fn check_name(name: &str) -> Result<(), AppError> {
    if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        Ok(())
    } else {
        Err(AppError::InvalidInput("the session name has a character tmux treats as special"))
    }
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
/// Fails with [`AppError::InvalidInput`] for a session name with a special character, an environment entry
/// with one, or a directory with `#`.
pub fn new_session_args(socket: &str, spec: &SessionSpec) -> Result<Vec<String>, AppError> {
    check_name(&spec.name)?;
    let env = spec.env.iter().map(|(k, v)| env_arg(k, v)).collect::<Result<Vec<_>, _>>()?;
    check_cwd(&spec.cwd)?;
    Ok(base(socket, &["new-session", "-d", "-s", &spec.name, "-c", &spec.cwd])
        .into_iter()
        .chain(env.into_iter().flatten())
        .chain(std::iter::once("--".to_owned()))
        .chain(spec.command.iter().cloned())
        .collect())
}

/// The arguments for `has-session`. The `=` prefix makes tmux match the exact name.
///
/// # Errors
///
/// Fails with [`AppError::InvalidInput`] for a session name with a special character.
pub fn has_session_args(socket: &str, name: &str) -> Result<Vec<String>, AppError> {
    check_name(name)?;
    Ok(base(socket, &["has-session", "-t", &format!("={name}")]))
}

/// The arguments for `kill-session`, for one session by exact name.
///
/// # Errors
///
/// Fails with [`AppError::InvalidInput`] for a session name with a special character.
pub fn kill_session_args(socket: &str, name: &str) -> Result<Vec<String>, AppError> {
    check_name(name)?;
    Ok(base(socket, &["kill-session", "-t", &format!("={name}")]))
}

impl Tmux for TmuxClient {
    fn create_session(&self, spec: &SessionSpec) -> Result<(), AppError> {
        if self.run(&new_session_args(&self.socket, spec)?)? { Ok(()) } else { Err(AppError::Runtime) }
    }

    fn has_session(&self, name: &str) -> Result<bool, AppError> {
        self.run(&has_session_args(&self.socket, name)?)
    }

    fn kill_session(&self, name: &str) -> Result<(), AppError> {
        if self.run(&kill_session_args(&self.socket, name)?)? { Ok(()) } else { Err(AppError::Runtime) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> SessionSpec {
        SessionSpec {
            name: "lb-abc123-x".to_owned(),
            cwd: "/w/x".to_owned(),
            env: vec![("A".to_owned(), "1".to_owned()), ("B".to_owned(), "two words".to_owned())],
            command: vec!["/bin/claude".to_owned(), "--session-id".to_owned(), "u".to_owned()],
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
        assert_eq!(has_session_args("s", "n").unwrap(), ["-L", "s", "has-session", "-t", "=n"]);
        assert_eq!(kill_session_args("s", "n").unwrap(), ["-L", "s", "kill-session", "-t", "=n"]);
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
    fn special_session_names_are_refused_everywhere() {
        for name in ["a#b", "a.b", "a:b", "#(x)", "", "a b"] {
            let spec = SessionSpec { name: name.to_owned(), ..spec() };
            assert!(new_session_args("s", &spec).is_err(), "{name}");
            assert!(has_session_args("s", name).is_err(), "{name}");
            assert!(kill_session_args("s", name).is_err(), "{name}");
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
            has_session_args("sock", "n").unwrap(),
            kill_session_args("sock", "n").unwrap(),
        ];
        for list in lists {
            assert_eq!(&list[..2], ["-L", "sock"]);
            assert!(!list.iter().any(|a| a.contains("kill-server")), "{list:?}");
        }
    }
}
