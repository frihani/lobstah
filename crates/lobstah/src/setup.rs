//! The `setup` command, planning part: resolves inputs, finds the tools and builds the service file text and commands.
//!
//! Nothing here runs a service manager. `setup_run` does that.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::paths::{Dirs, PathError};

const DEFAULT_LABEL: &str = "com.lobstah.daemon";
const DEFAULT_UNIT: &str = "lobstah.service";
const MAX_LABEL: usize = 100;
const DEFAULT_RETRY_MS: u64 = 1000;

/// The service manager of this OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Macos,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") { Self::Macos } else { Self::Linux }
    }

    pub(crate) fn system_dirs(self) -> &'static [&'static str] {
        match self {
            Self::Macos => &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"],
            Self::Linux => &["/usr/local/bin", "/usr/bin", "/bin", "/usr/local/sbin", "/usr/sbin", "/sbin"],
        }
    }
}

/// Why setup refuses. Nothing has changed when one of these is returned before the first write.
#[derive(Debug, PartialEq, Eq)]
pub enum SetupError {
    NoTmux,
    NoClaude,
    ExeNotAbsolute(PathBuf),
    NoExe,
    BadLabel(String),
    NoHome,
    NotAbsolute { name: &'static str },
    NotText(PathBuf),
    ColonInPath(PathBuf),
    BadRetryMs(String),
    Paths(PathError),
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTmux => f.write_str("tmux was not found on PATH; install it first"),
            Self::NoClaude => f.write_str("claude was not found on PATH; install Claude Code first"),
            Self::ExeNotAbsolute(p) => write!(f, "the path of this program is not absolute: {}", p.display()),
            Self::NoExe => f.write_str("cannot resolve the path of this program"),
            Self::BadLabel(l) => {
                write!(f, "bad label {l:?}: use 1 to {MAX_LABEL} letters, digits, dots, dashes or underscores")
            }
            Self::NoHome => f.write_str("HOME is not set to an absolute path"),
            Self::NotAbsolute { name } => write!(f, "{name} must be an absolute path"),
            Self::NotText(p) => write!(f, "path is not valid text: {}", p.display()),
            Self::ColonInPath(p) => write!(f, "a PATH directory holds a colon: {}", p.display()),
            Self::BadRetryMs(v) => write!(f, "LOBSTAH_SETUP_RETRY_MS must be a whole number of milliseconds: {v:?}"),
            Self::Paths(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SetupError {}

impl From<PathError> for SetupError {
    fn from(e: PathError) -> Self {
        Self::Paths(e)
    }
}

/// Everything read from the environment, so planning needs no environment access.
#[derive(Clone, Debug)]
pub struct Inputs {
    pub platform: Platform,
    pub exe: PathBuf,
    pub uid: u32,
    pub home: Option<PathBuf>,
    pub service_dir: Option<PathBuf>,
    pub manager: Option<PathBuf>,
    pub label_env: Option<String>,
    pub path_var: OsString,
    pub state: PathBuf,
    pub passthrough: Vec<(&'static str, String)>,
    /// The wait between two load tries.
    pub retry_wait: Duration,
}

impl Inputs {
    /// Reads the values from `lookup`. `exe` is the canonical path of the running binary.
    ///
    /// # Errors
    ///
    /// Fails when a directory override is bad or an override is not an absolute path.
    pub fn resolve(
        platform: Platform,
        exe: Option<&Path>,
        uid: u32,
        lookup: impl Fn(&str) -> Option<OsString>,
        is_dir: impl Fn(&Path) -> bool,
    ) -> Result<Self, SetupError> {
        let set = |name: &str| lookup(name).filter(|v| !v.is_empty());
        let absolute = |name: &'static str| match set(name).map(PathBuf::from) {
            Some(p) if p.is_absolute() => Ok(Some(p)),
            Some(_) => Err(SetupError::NotAbsolute { name }),
            None => Ok(None),
        };
        let dirs = Dirs::resolve(&lookup, is_dir)?;
        let text = |p: PathBuf| p.to_str().map(str::to_owned).ok_or(SetupError::NotText(p));
        let mut passthrough = Vec::new(); // no-mut: filled from three optional values
        if set("LOBSTAH_STATE_DIR").is_some() {
            passthrough.push(("LOBSTAH_STATE_DIR", text(dirs.state.clone())?));
        }
        if set("LOBSTAH_CONFIG_DIR").is_some() {
            passthrough.push(("LOBSTAH_CONFIG_DIR", text(dirs.config.clone())?));
        }
        if let Some(socket) = set("LOBSTAH_TMUX_SOCKET") {
            passthrough.push(("LOBSTAH_TMUX_SOCKET", text(PathBuf::from(socket))?));
        }
        let retry_wait = match set("LOBSTAH_SETUP_RETRY_MS") {
            None => Duration::from_millis(DEFAULT_RETRY_MS),
            Some(v) => v
                .to_str()
                .and_then(|t| t.parse::<u64>().ok())
                .map(Duration::from_millis)
                .ok_or_else(|| SetupError::BadRetryMs(v.to_string_lossy().into_owned()))?,
        };
        let manager_name = match platform {
            Platform::Macos => "LOBSTAH_LAUNCHCTL",
            Platform::Linux => "LOBSTAH_SYSTEMCTL",
        };
        Ok(Self {
            platform,
            exe: exe.ok_or(SetupError::NoExe)?.to_path_buf(),
            uid,
            home: set("HOME").map(PathBuf::from).filter(|p| p.is_absolute()),
            service_dir: absolute("LOBSTAH_SERVICE_DIR")?,
            manager: absolute(manager_name)?,
            label_env: set("LOBSTAH_SERVICE_LABEL").and_then(|v| v.into_string().ok()),
            path_var: lookup("PATH").unwrap_or_default(),
            state: dirs.state,
            passthrough,
            retry_wait,
        })
    }
}

/// One service-manager command. Exit codes in `gone` mean the job was not loaded and are not errors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    pub program: String,
    pub args: Vec<String>,
    pub gone: &'static [i32],
    /// Exit codes that mean the old job is still being released, so the command may be tried again.
    pub busy: &'static [i32],
}

impl fmt::Display for Cmd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.program)?;
        self.args.iter().try_for_each(|a| write!(f, " {a}"))
    }
}

/// The job to install or remove: its name, its file and the commands that act on it.
#[derive(Clone, Debug)]
pub struct Target {
    pub platform: Platform,
    pub label: String,
    pub file: PathBuf,
    program: String,
    uid: u32,
}

fn valid_label(label: &str) -> bool {
    let chars = label.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    chars && !label.is_empty() && label.len() <= MAX_LABEL && !label.starts_with('.')
}

impl Target {
    /// The flag wins over `LOBSTAH_SERVICE_LABEL`. A Linux label gets `.service` when it lacks it.
    ///
    /// # Errors
    ///
    /// Fails on a bad label or when the service directory cannot be found.
    pub fn resolve(inputs: &Inputs, flag: Option<&str>) -> Result<Self, SetupError> {
        let given = flag.or(inputs.label_env.as_deref());
        if let Some(l) = given.filter(|l| !valid_label(l)) {
            return Err(SetupError::BadLabel(l.to_owned()));
        }
        let home = || inputs.home.clone().ok_or(SetupError::NoHome);
        let (label, name, dir, default_manager) = match inputs.platform {
            Platform::Macos => {
                let label = given.unwrap_or(DEFAULT_LABEL).to_owned();
                let dir =
                    inputs.service_dir.clone().map_or_else(|| home().map(|h| h.join("Library/LaunchAgents")), Ok)?;
                let name = format!("{label}.plist");
                (label, name, dir, "launchctl")
            }
            Platform::Linux => {
                let unit = match given {
                    Some(l) if l.ends_with(".service") => l.to_owned(),
                    Some(l) => format!("{l}.service"),
                    None => DEFAULT_UNIT.to_owned(),
                };
                let dir =
                    inputs.service_dir.clone().map_or_else(|| home().map(|h| h.join(".config/systemd/user")), Ok)?;
                (unit.clone(), unit, dir, "systemctl")
            }
        };
        let program =
            inputs.manager.as_deref().map_or_else(|| default_manager.to_owned(), |p| p.to_string_lossy().into_owned());
        Ok(Self { platform: inputs.platform, label, file: dir.join(name), program, uid: inputs.uid })
    }

    fn cmd(&self, args: &[&str], gone: &'static [i32]) -> Cmd {
        Cmd { program: self.program.clone(), args: args.iter().map(|a| (*a).to_owned()).collect(), gone, busy: &[] }
    }

    fn domain(&self) -> String {
        format!("gui/{}", self.uid)
    }

    /// Stops the old job. Run it whether or not the old file exists, because launchd keys jobs by label.
    pub fn stop(&self) -> Cmd {
        match self.platform {
            Platform::Macos => self.cmd(&["bootout", &format!("{}/{}", self.domain(), self.label)], &[3, 113]),
            Platform::Linux => self.cmd(&["--user", "stop", &self.label], &[5]),
        }
    }

    /// Loads the new file.
    pub fn load(&self) -> Vec<Cmd> {
        match self.platform {
            Platform::Macos => vec![
                self.cmd(&["enable", &format!("{}/{}", self.domain(), self.label)], &[]),
                Cmd { busy: &[5], ..self.cmd(&["bootstrap", &self.domain(), &self.file.to_string_lossy()], &[]) },
            ],
            Platform::Linux => vec![
                self.cmd(&["--user", "daemon-reload"], &[]),
                self.cmd(&["--user", "enable", "--now", &self.label], &[]),
            ],
        }
    }

    /// Unloads the job before its file is removed.
    pub fn unload(&self) -> Cmd {
        match self.platform {
            Platform::Macos => self.stop(),
            Platform::Linux => self.cmd(&["--user", "disable", "--now", &self.label], &[5]),
        }
    }

    /// Runs after the file is removed.
    pub fn after_remove(&self) -> Vec<Cmd> {
        match self.platform {
            Platform::Macos => Vec::new(),
            Platform::Linux => vec![self.cmd(&["--user", "daemon-reload"], &[])],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let owned: Vec<(String, String)> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        move |name| owned.iter().find(|(k, _)| k == name).map(|(_, v)| OsString::from(v))
    }

    fn inputs(platform: Platform, pairs: &[(&str, &str)]) -> Result<Inputs, SetupError> {
        let exe = PathBuf::from("/opt/bin/lobstah");
        Inputs::resolve(platform, Some(&exe), 501, lookup(pairs), |_| false)
    }

    #[test]
    fn default_targets_use_the_home_directories() {
        let i = inputs(Platform::Macos, &[("HOME", "/Users/u")]).unwrap();
        let t = Target::resolve(&i, None).unwrap();
        assert_eq!(t.label, "com.lobstah.daemon");
        assert_eq!(t.file, Path::new("/Users/u/Library/LaunchAgents/com.lobstah.daemon.plist"));
        let i = inputs(Platform::Linux, &[("HOME", "/home/u")]).unwrap();
        let t = Target::resolve(&i, None).unwrap();
        assert_eq!(t.label, "lobstah.service");
        assert_eq!(t.file, Path::new("/home/u/.config/systemd/user/lobstah.service"));
    }

    #[test]
    fn the_flag_beats_the_environment_label() {
        let pairs = [("HOME", "/h"), ("LOBSTAH_SERVICE_LABEL", "com.env")];
        let i = inputs(Platform::Macos, &pairs).unwrap();
        assert_eq!(Target::resolve(&i, None).unwrap().label, "com.env");
        assert_eq!(Target::resolve(&i, Some("com.flag")).unwrap().label, "com.flag");
        let i = inputs(Platform::Linux, &pairs).unwrap();
        assert_eq!(Target::resolve(&i, None).unwrap().label, "com.env.service");
        assert_eq!(
            Target::resolve(&i, Some("x.service")).unwrap().file,
            Path::new("/h/.config/systemd/user/x.service")
        );
    }

    #[test]
    fn a_bad_label_is_refused() {
        let i = inputs(Platform::Macos, &[("HOME", "/h")]).unwrap();
        for bad in ["", "a/b", "../x", ".hidden", "a b", "a;b", &"x".repeat(101)] {
            assert!(matches!(Target::resolve(&i, Some(bad)), Err(SetupError::BadLabel(_))), "{bad:?}");
        }
    }

    #[test]
    fn overrides_replace_the_service_directory_and_the_manager() {
        let pairs = [
            ("HOME", "/h"),
            ("LOBSTAH_SERVICE_DIR", "/box/svc"),
            ("LOBSTAH_LAUNCHCTL", "/box/fake"),
            ("LOBSTAH_SYSTEMCTL", "/box/sys"),
        ];
        let t = Target::resolve(&inputs(Platform::Macos, &pairs).unwrap(), None).unwrap();
        assert_eq!(t.file, Path::new("/box/svc/com.lobstah.daemon.plist"));
        assert_eq!(t.stop().program, "/box/fake");
        let t = Target::resolve(&inputs(Platform::Linux, &pairs).unwrap(), None).unwrap();
        assert_eq!(t.stop().program, "/box/sys");
        let t = Target::resolve(&inputs(Platform::Linux, &[("HOME", "/h")]).unwrap(), None).unwrap();
        assert_eq!(t.stop().program, "systemctl");
    }

    #[test]
    fn a_relative_override_is_refused_and_no_home_is_refused() {
        let e = inputs(Platform::Linux, &[("HOME", "/h"), ("LOBSTAH_SYSTEMCTL", "systemctl")]).unwrap_err();
        assert_eq!(e, SetupError::NotAbsolute { name: "LOBSTAH_SYSTEMCTL" });
        let e = inputs(Platform::Linux, &[("HOME", "/h"), ("LOBSTAH_SERVICE_DIR", "svc")]).unwrap_err();
        assert_eq!(e, SetupError::NotAbsolute { name: "LOBSTAH_SERVICE_DIR" });
        let e = inputs(Platform::Linux, &[]).unwrap_err();
        assert_eq!(e, SetupError::Paths(PathError::NoHome));
        let i = Inputs { home: None, ..inputs(Platform::Linux, &[("HOME", "/h")]).unwrap() };
        assert_eq!(Target::resolve(&i, None).unwrap_err(), SetupError::NoHome);
    }

    #[test]
    fn macos_commands_use_the_gui_domain() {
        let i = inputs(Platform::Macos, &[("HOME", "/h"), ("LOBSTAH_SERVICE_DIR", "/svc")]).unwrap();
        let t = Target::resolve(&i, Some("com.x")).unwrap();
        assert_eq!(t.stop().args, ["bootout", "gui/501/com.x"]);
        assert_eq!(t.stop().gone, [3, 113]);
        assert_eq!(t.load().len(), 2);
        assert_eq!(t.load()[0].args, ["enable", "gui/501/com.x"]);
        assert_eq!(t.load()[1].args, ["bootstrap", "gui/501", "/svc/com.x.plist"]);
        assert_eq!(t.load()[1].busy, [5]);
        assert!(t.load()[0].busy.is_empty() && t.stop().busy.is_empty());
        assert_eq!(t.unload(), t.stop());
        assert!(t.after_remove().is_empty());
    }

    #[test]
    fn linux_commands_use_the_user_manager() {
        let i = inputs(Platform::Linux, &[("HOME", "/h"), ("LOBSTAH_SERVICE_DIR", "/svc")]).unwrap();
        let t = Target::resolve(&i, None).unwrap();
        assert_eq!(t.stop().args, ["--user", "stop", "lobstah.service"]);
        let load = t.load();
        assert_eq!(load[0].args, ["--user", "daemon-reload"]);
        assert_eq!(load[1].args, ["--user", "enable", "--now", "lobstah.service"]);
        assert_eq!(t.unload().args, ["--user", "disable", "--now", "lobstah.service"]);
        assert_eq!(t.after_remove()[0].args, ["--user", "daemon-reload"]);
        assert_eq!(t.load()[1].to_string(), "systemctl --user enable --now lobstah.service");
    }

    #[test]
    fn passthrough_holds_only_variables_that_are_set() {
        let none = inputs(Platform::Linux, &[("HOME", "/h")]).unwrap();
        assert!(none.passthrough.is_empty());
        let empty = inputs(Platform::Linux, &[("HOME", "/h"), ("LOBSTAH_STATE_DIR", "")]).unwrap();
        assert!(empty.passthrough.is_empty());
        let pairs = [
            ("HOME", "/h"),
            ("LOBSTAH_STATE_DIR", "~/st"),
            ("LOBSTAH_CONFIG_DIR", "/cfg"),
            ("LOBSTAH_TMUX_SOCKET", "sk"),
        ];
        let all = inputs(Platform::Linux, &pairs).unwrap();
        let want = [("LOBSTAH_STATE_DIR", "/h/st"), ("LOBSTAH_CONFIG_DIR", "/cfg"), ("LOBSTAH_TMUX_SOCKET", "sk")];
        let got: Vec<(&str, &str)> = all.passthrough.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn the_retry_wait_defaults_to_one_second_and_reads_the_override() {
        let none = inputs(Platform::Macos, &[("HOME", "/h")]).unwrap();
        assert_eq!(none.retry_wait, Duration::from_millis(1000));
        let zero = inputs(Platform::Macos, &[("HOME", "/h"), ("LOBSTAH_SETUP_RETRY_MS", "0")]).unwrap();
        assert_eq!(zero.retry_wait, Duration::ZERO);
        let empty = inputs(Platform::Macos, &[("HOME", "/h"), ("LOBSTAH_SETUP_RETRY_MS", "")]).unwrap();
        assert_eq!(empty.retry_wait, Duration::from_millis(1000));
        for bad in ["-1", "1.5", "fast"] {
            let e = inputs(Platform::Macos, &[("HOME", "/h"), ("LOBSTAH_SETUP_RETRY_MS", bad)]).unwrap_err();
            assert_eq!(e, SetupError::BadRetryMs(bad.to_owned()));
        }
    }

    #[test]
    fn a_missing_binary_path_is_refused() {
        let e = Inputs::resolve(Platform::Linux, None, 1, lookup(&[("HOME", "/h")]), |_| false).unwrap_err();
        assert_eq!(e, SetupError::NoExe);
    }
}
