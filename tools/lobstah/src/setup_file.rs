//! The `setup` command, file part: finds the tools and builds the service file text.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::service::{self, ServiceSpec};
use crate::setup::{Inputs, Platform, SetupError, Target};

/// The directories that hold `tmux` and `claude`, as found on PATH.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tools {
    pub tmux_dir: PathBuf,
    pub claude_dir: PathBuf,
}

/// The directory of the first executable file `name` on `path_var`. A relative PATH entry is skipped.
pub fn which(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|d| d.is_absolute())
        .find(|d| std::fs::metadata(d.join(name)).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
}

/// Finds both tools.
///
/// # Errors
///
/// Fails when `tmux` or `claude` is not on PATH.
pub fn find_tools(path_var: &OsStr) -> Result<Tools, SetupError> {
    let tmux_dir = which("tmux", path_var).ok_or(SetupError::NoTmux)?;
    let claude_dir = which("claude", path_var).ok_or(SetupError::NoClaude)?;
    Ok(Tools { tmux_dir, claude_dir })
}

/// The service `PATH`, without repeats and in this order: the directory of the `lobstah` binary,
/// the `tmux` and `claude` directories, every absolute entry of the setup-time `PATH`, then the system directories.
///
/// The daemon passes this to tmux and to Claude sessions, so tools found at setup time stay reachable.
///
/// # Errors
///
/// Fails when a directory is not text or holds a colon.
pub fn service_path(
    platform: Platform,
    exe_dir: Option<&Path>,
    tools: &Tools,
    path_var: &OsStr,
) -> Result<String, SetupError> {
    let first = exe_dir.map(Path::to_path_buf).into_iter().chain([tools.tmux_dir.clone(), tools.claude_dir.clone()]);
    let setup = std::env::split_paths(path_var).filter(|d| d.is_absolute());
    let system = platform.system_dirs().iter().map(PathBuf::from);
    let mut parts: Vec<String> = Vec::new(); // no-mut: collects with a repeat check
    for dir in first.chain(setup).chain(system) {
        let text = dir.to_str().ok_or_else(|| SetupError::NotText(dir.clone()))?;
        if text.contains(':') {
            return Err(SetupError::ColonInPath(dir));
        }
        if !parts.iter().any(|p| p == text) {
            parts.push(text.to_owned());
        }
    }
    Ok(parts.join(":"))
}

/// The text of the service file for `target`.
///
/// # Errors
///
/// Fails when the binary path is not absolute or a path is not text.
pub fn render(inputs: &Inputs, target: &Target, tools: &Tools) -> Result<String, SetupError> {
    if !inputs.exe.is_absolute() {
        return Err(SetupError::ExeNotAbsolute(inputs.exe.clone()));
    }
    let text = |p: &Path| p.to_str().map(str::to_owned).ok_or_else(|| SetupError::NotText(p.to_path_buf()));
    let exe = text(&inputs.exe)?;
    let log_dir = text(&log_dir(&inputs.state))?;
    let path = service_path(target.platform, inputs.exe.parent(), tools, &inputs.path_var)?;
    let env: Vec<(&str, &str)> = inputs.passthrough.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let spec = ServiceSpec { label: &target.label, exe: &exe, path: &path, log_dir: &log_dir, env: &env };
    Ok(match target.platform {
        Platform::Macos => service::launchd_plist(&spec),
        Platform::Linux => service::systemd_unit(&spec),
    })
}

/// Where the daemon log goes.
pub fn log_dir(state: &Path) -> PathBuf {
    state.join("logs")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::ffi::OsString;

    fn lookup(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let owned: Vec<(String, String)> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        move |name| owned.iter().find(|(k, _)| k == name).map(|(_, v)| OsString::from(v))
    }

    fn inputs(platform: Platform, pairs: &[(&str, &str)]) -> Inputs {
        let exe = PathBuf::from("/opt/bin/lobstah");
        Inputs::resolve(platform, Some(&exe), 501, lookup(pairs), |_| false).unwrap()
    }

    fn tools() -> Tools {
        Tools { tmux_dir: PathBuf::from("/opt/tmuxbin"), claude_dir: PathBuf::from("/home/u/.local/bin") }
    }

    fn script(dir: &Path, name: &str, mode: u32) {
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn svc_path(platform: Platform, exe_dir: &str, tools: &Tools, path_var: &str) -> Result<String, SetupError> {
        service_path(platform, Some(Path::new(exe_dir)), tools, OsStr::new(path_var))
    }

    #[test]
    fn the_service_path_lists_the_binary_then_tools_then_setup_path_then_system_directories() {
        let p = svc_path(Platform::Linux, "/opt/bin", &tools(), "/home/u/.cargo/bin:/usr/bin:/x").unwrap();
        let want = "/opt/bin:/opt/tmuxbin:/home/u/.local/bin:/home/u/.cargo/bin:/usr/bin:/x:\
                    /usr/local/bin:/bin:/usr/local/sbin:/usr/sbin:/sbin";
        assert_eq!(p, want);
        let same = Tools { tmux_dir: PathBuf::from("/usr/bin"), claude_dir: PathBuf::from("/usr/bin") };
        let p = svc_path(Platform::Macos, "/usr/bin", &same, "").unwrap();
        assert!(p.starts_with("/usr/bin:/opt/homebrew/bin:"), "{p}");
        assert!(svc_path(Platform::Macos, "/opt/bin", &tools(), "").unwrap().contains(":/opt/homebrew/bin:"));
        let colon = Tools { tmux_dir: PathBuf::from("/a:b"), ..tools() };
        assert!(matches!(svc_path(Platform::Linux, "/opt/bin", &colon, ""), Err(SetupError::ColonInPath(_))));
    }

    #[test]
    fn the_service_path_drops_repeats_keeps_the_first_place_and_skips_relative_and_empty_entries() {
        let p = svc_path(Platform::Linux, "/opt/bin", &tools(), "rel:/b::/opt/bin:./c:/b:/opt/tmuxbin:/d").unwrap();
        let dirs: Vec<&str> = p.split(':').collect();
        assert_eq!(dirs[..5], ["/opt/bin", "/opt/tmuxbin", "/home/u/.local/bin", "/b", "/d"]);
        assert!(dirs.iter().all(|d| d.starts_with('/')), "{p}");
        let unique: std::collections::BTreeSet<&&str> = dirs.iter().collect();
        assert_eq!(unique.len(), dirs.len(), "{p}");
    }

    #[test]
    fn the_binary_directory_comes_first_and_render_uses_the_inputs() {
        let pairs = [("HOME", "/h"), ("PATH", "/older/bin:/home/u/.cargo/bin")];
        let i = inputs(Platform::Linux, &pairs);
        let text = render(&i, &Target::resolve(&i, None).unwrap(), &tools()).unwrap();
        let line = text.lines().find(|l| l.starts_with("Environment=\"PATH=")).unwrap();
        assert!(line.starts_with("Environment=\"PATH=/opt/bin:/opt/tmuxbin:/home/u/.local/bin:/older/bin:"), "{line}");
        assert!(line.contains(":/home/u/.cargo/bin:/usr/local/bin:"), "{line}");
        assert_eq!(
            service_path(Platform::Linux, None, &tools(), OsStr::new("")).unwrap().split(':').next(),
            Some("/opt/tmuxbin")
        );
    }

    #[test]
    fn render_builds_the_file_for_each_platform() {
        let pairs = [("HOME", "/h"), ("LOBSTAH_STATE_DIR", "/st"), ("LOBSTAH_SERVICE_LABEL", "com.t")];
        let i = inputs(Platform::Macos, &pairs);
        let text = render(&i, &Target::resolve(&i, None).unwrap(), &tools()).unwrap();
        assert!(text.contains("<string>/opt/bin/lobstah</string>"));
        assert!(text.contains("<string>com.t</string>"));
        assert!(text.contains("<string>/st/logs/daemon.log</string>"));
        assert!(text.contains("<key>LOBSTAH_STATE_DIR</key>"));
        let i = inputs(Platform::Linux, &pairs);
        let text = render(&i, &Target::resolve(&i, None).unwrap(), &tools()).unwrap();
        assert!(text.contains("ExecStart=\"/opt/bin/lobstah\" daemon\n"));
        assert!(text.contains("Environment=\"LOBSTAH_STATE_DIR=/st\"\n"));
    }

    #[test]
    fn render_refuses_a_relative_binary_path() {
        let i = inputs(Platform::Linux, &[("HOME", "/h")]);
        let t = Target::resolve(&i, None).unwrap();
        let rel = Inputs { exe: PathBuf::from("bin/lobstah"), ..i };
        assert_eq!(render(&rel, &t, &tools()).unwrap_err(), SetupError::ExeNotAbsolute(PathBuf::from("bin/lobstah")));
    }

    #[test]
    fn which_finds_executable_files_in_absolute_entries_only() {
        let dir = TestDir::new();
        let (a, b) = (dir.0.join("a"), dir.0.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        script(&a, "tmux", 0o644);
        script(&b, "tmux", 0o755);
        script(&b, "claude", 0o755);
        let path = std::env::join_paths([PathBuf::from("rel"), a, b.clone()]).unwrap();
        assert_eq!(which("tmux", &path), Some(b.clone()));
        assert_eq!(find_tools(&path), Ok(Tools { tmux_dir: b.clone(), claude_dir: b }));
        assert_eq!(which("nothing", &path), None);
    }

    #[test]
    fn find_tools_names_the_missing_tool() {
        let dir = TestDir::new();
        let path = dir.0.clone().into_os_string();
        assert_eq!(find_tools(&path), Err(SetupError::NoTmux));
        script(&dir.0, "tmux", 0o755);
        assert_eq!(find_tools(&path), Err(SetupError::NoClaude));
    }
}
