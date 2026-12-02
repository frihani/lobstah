//! Config and state directories, and the Unix socket path with its length limit.

use std::ffi::OsString;
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Longest socket path in bytes: `sun_path` is 104 bytes on macOS, minus the NUL.
#[cfg(target_os = "macos")]
pub const MAX_SOCKET_PATH: usize = 103;

/// Longest socket path in bytes: `sun_path` is 108 bytes on Linux, minus the NUL.
#[cfg(not(target_os = "macos"))]
pub const MAX_SOCKET_PATH: usize = 107;

const SOCKET_NAME: &str = "lobstah.sock";

/// The directories Lobstah reads and writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dirs {
    pub config: PathBuf,
    pub state: PathBuf,
}

/// Why a path could not be built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    /// No override is set and `HOME` is missing or not absolute.
    NoHome,
    /// A `LOBSTAH_*_DIR` value is neither absolute nor `~`-relative.
    RelativeOverride { name: &'static str },
    /// The socket path is longer than the OS allows.
    SocketTooLong { len: usize, max: usize },
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoHome => f.write_str("HOME is not set to an absolute path"),
            Self::RelativeOverride { name } => {
                write!(f, "{name} must be an absolute path or start with ~/")
            }
            Self::SocketTooLong { len, max } => {
                write!(f, "socket path is {len} bytes, the limit is {max}")
            }
        }
    }
}

impl std::error::Error for PathError {}

impl Dirs {
    /// Resolves the directories from environment values given by `lookup`.
    ///
    /// `is_dir` tells whether a directory exists, so this function does no IO itself.
    ///
    /// Config, first match wins:
    /// 1. `LOBSTAH_CONFIG_DIR`.
    /// 2. `~/.lobstah`, when that directory exists.
    /// 3. `$XDG_CONFIG_HOME/lobstah` or `~/.config/lobstah` (legacy), when it exists.
    /// 4. `~/.lobstah`.
    ///
    /// State: `LOBSTAH_STATE_DIR`, then `$XDG_STATE_HOME/lobstah`, then
    /// `~/.local/state/lobstah`.
    ///
    /// An override may start with `~/` or be `~`. Any other relative override is an error.
    /// A relative `XDG_*` value is ignored, as the XDG spec says. An empty override is unset.
    ///
    /// # Errors
    ///
    /// Fails with [`PathError::NoHome`] when a directory needs `HOME` and it is unusable.
    /// Fails with [`PathError::RelativeOverride`] for a relative `LOBSTAH_*_DIR` value.
    pub fn resolve(
        lookup: impl Fn(&str) -> Option<OsString>,
        is_dir: impl Fn(&Path) -> bool,
    ) -> Result<Self, PathError> {
        let absolute = |name: &str| lookup(name).map(PathBuf::from).filter(|p| p.is_absolute());
        let home = || absolute("HOME").ok_or(PathError::NoHome);
        let override_dir = |name: &'static str| -> Result<Option<PathBuf>, PathError> {
            let Some(raw) = lookup(name).filter(|v| !v.is_empty()) else {
                return Ok(None);
            };
            let path = PathBuf::from(raw);
            if let Ok(rest) = path.strip_prefix("~") {
                let base = home()?;
                return Ok(Some(if rest.as_os_str().is_empty() { base } else { base.join(rest) }));
            }
            if path.is_absolute() { Ok(Some(path)) } else { Err(PathError::RelativeOverride { name }) }
        };
        let config = match override_dir("LOBSTAH_CONFIG_DIR")? {
            Some(dir) => dir,
            None => {
                let home = home()?;
                let consolidated = home.join(".lobstah");
                let legacy = absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("lobstah");
                if is_dir(&consolidated) || !is_dir(&legacy) { consolidated } else { legacy }
            }
        };
        let state = match override_dir("LOBSTAH_STATE_DIR")? {
            Some(dir) => dir,
            None => match absolute("XDG_STATE_HOME") {
                Some(base) => base.join("lobstah"),
                None => home()?.join(".local").join("state").join("lobstah"),
            },
        };
        Ok(Self { config, state })
    }

    /// The daemon socket path inside the state directory.
    ///
    /// # Errors
    ///
    /// Fails with [`PathError::SocketTooLong`] when the path exceeds [`MAX_SOCKET_PATH`].
    pub fn socket(&self) -> Result<PathBuf, PathError> {
        socket_path(&self.state)
    }
}

/// The socket path `state_dir/lobstah.sock`, checked against the OS limit.
///
/// # Errors
///
/// Fails with [`PathError::SocketTooLong`] when the path exceeds [`MAX_SOCKET_PATH`].
pub fn socket_path(state_dir: &Path) -> Result<PathBuf, PathError> {
    let path = state_dir.join(SOCKET_NAME);
    let len = path.as_os_str().as_bytes().len();
    if len > MAX_SOCKET_PATH {
        return Err(PathError::SocketTooLong { len, max: MAX_SOCKET_PATH });
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let owned: Vec<(String, String)> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        move |name| owned.iter().find(|(k, _)| k == name).map(|(_, v)| OsString::from(v))
    }

    fn none(_: &Path) -> bool {
        false
    }

    fn exists(dirs: &'static [&'static str]) -> impl Fn(&Path) -> bool {
        move |p| dirs.iter().any(|d| p == Path::new(d))
    }

    #[test]
    fn fresh_install_uses_dot_lobstah() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h")]), none).unwrap();
        assert_eq!(dirs.config, Path::new("/h/.lobstah"));
        assert_eq!(dirs.state, Path::new("/h/.local/state/lobstah"));
    }

    #[test]
    fn existing_dot_lobstah_is_used() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h")]), exists(&["/h/.lobstah"])).unwrap();
        assert_eq!(dirs.config, Path::new("/h/.lobstah"));
    }

    #[test]
    fn legacy_config_dir_is_used_when_only_it_exists() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h")]), exists(&["/h/.config/lobstah"])).unwrap();
        assert_eq!(dirs.config, Path::new("/h/.config/lobstah"));
    }

    #[test]
    fn legacy_config_dir_follows_xdg_config_home() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h"), ("XDG_CONFIG_HOME", "/xc")]), exists(&["/xc/lobstah"])).unwrap();
        assert_eq!(dirs.config, Path::new("/xc/lobstah"));
    }

    #[test]
    fn dot_lobstah_beats_the_legacy_dir() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h")]), exists(&["/h/.lobstah", "/h/.config/lobstah"])).unwrap();
        assert_eq!(dirs.config, Path::new("/h/.lobstah"));
    }

    #[test]
    fn xdg_config_home_without_a_dir_still_gives_dot_lobstah() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h"), ("XDG_CONFIG_HOME", "/xc")]), none).unwrap();
        assert_eq!(dirs.config, Path::new("/h/.lobstah"));
    }

    #[test]
    fn xdg_state_home_beats_home() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h"), ("XDG_STATE_HOME", "/xs")]), none).unwrap();
        assert_eq!(dirs.state, Path::new("/xs/lobstah"));
    }

    #[test]
    fn own_override_beats_everything() {
        let dirs = Dirs::resolve(
            env(&[
                ("LOBSTAH_CONFIG_DIR", "/c"),
                ("LOBSTAH_STATE_DIR", "/s"),
                ("XDG_CONFIG_HOME", "/xc"),
                ("XDG_STATE_HOME", "/xs"),
            ]),
            exists(&["/h/.lobstah", "/xc/lobstah"]),
        )
        .unwrap();
        assert_eq!(dirs.config, Path::new("/c"));
        assert_eq!(dirs.state, Path::new("/s"));
    }

    #[test]
    fn override_expands_a_leading_tilde() {
        let dirs =
            Dirs::resolve(env(&[("HOME", "/h"), ("LOBSTAH_CONFIG_DIR", "~/cfg"), ("LOBSTAH_STATE_DIR", "~")]), none)
                .unwrap();
        assert_eq!(dirs.config, Path::new("/h/cfg"));
        assert_eq!(dirs.state, Path::new("/h"));
    }

    #[test]
    fn tilde_override_without_home_fails() {
        let result = Dirs::resolve(env(&[("LOBSTAH_CONFIG_DIR", "~/cfg")]), none);
        assert_eq!(result, Err(PathError::NoHome));
    }

    #[test]
    fn relative_override_is_rejected() {
        let config = Dirs::resolve(env(&[("HOME", "/h"), ("LOBSTAH_CONFIG_DIR", "rel")]), none);
        assert_eq!(config, Err(PathError::RelativeOverride { name: "LOBSTAH_CONFIG_DIR" }));
        let state = Dirs::resolve(env(&[("HOME", "/h"), ("LOBSTAH_STATE_DIR", "./s")]), none);
        assert_eq!(state, Err(PathError::RelativeOverride { name: "LOBSTAH_STATE_DIR" }));
        assert!(config.unwrap_err().to_string().contains("absolute"));
    }

    #[test]
    fn empty_override_counts_as_unset() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h"), ("LOBSTAH_CONFIG_DIR", "")]), none).unwrap();
        assert_eq!(dirs.config, Path::new("/h/.lobstah"));
    }

    #[test]
    fn relative_xdg_values_are_ignored() {
        let dirs = Dirs::resolve(
            env(&[("HOME", "/h"), ("XDG_STATE_HOME", "rel"), ("XDG_CONFIG_HOME", "rel")]),
            exists(&["/h/.config/lobstah"]),
        )
        .unwrap();
        assert_eq!(dirs.state, Path::new("/h/.local/state/lobstah"));
        assert_eq!(dirs.config, Path::new("/h/.config/lobstah"));
    }

    #[test]
    fn missing_home_fails() {
        assert_eq!(Dirs::resolve(env(&[]), none), Err(PathError::NoHome));
        assert_eq!(Dirs::resolve(env(&[("HOME", "relative")]), none), Err(PathError::NoHome));
    }

    fn state_dir_for_socket_len(total: usize) -> PathBuf {
        let tail = format!("/{SOCKET_NAME}").len();
        PathBuf::from(format!("/{}", "a".repeat(total - tail - 1)))
    }

    #[test]
    fn socket_at_the_limit_is_accepted() {
        let path = socket_path(&state_dir_for_socket_len(MAX_SOCKET_PATH)).unwrap();
        assert_eq!(path.as_os_str().len(), MAX_SOCKET_PATH);
    }

    #[test]
    fn socket_one_byte_over_is_rejected() {
        let err = socket_path(&state_dir_for_socket_len(MAX_SOCKET_PATH + 1)).unwrap_err();
        assert_eq!(err, PathError::SocketTooLong { len: MAX_SOCKET_PATH + 1, max: MAX_SOCKET_PATH });
        assert!(err.to_string().contains("limit"));
    }

    #[test]
    fn dirs_socket_uses_the_state_dir() {
        let dirs = Dirs::resolve(env(&[("HOME", "/h")]), none).unwrap();
        assert_eq!(dirs.socket().unwrap(), Path::new("/h/.local/state/lobstah/lobstah.sock"));
    }
}
