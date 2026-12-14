use crate::error::{HarnessError, refuse};
use crate::sandbox::{FORBIDDEN_SUBCOMMANDS, Output, Sandbox, unique_name, validate_env, wait_for};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(20);

/// Binaries that passed the guard in this process.
static CHECKED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The pure guard. `bin` and `go` are canonical paths. `version` is the output of `<bin> version`.
/// The Rust build prints four lines and the last is `  rust: ...`. The Go original prints four lines and the last is `  go: ...`.
fn decide(bin: &Path, go: Option<&Path>, version: &str) -> Result<(), HarnessError> {
    if go == Some(bin) {
        return refuse("cli_run refuses the original binary (LOBSTAH_ACC_GO_BIN): its `run` executes a shell command");
    }
    let mut lines = version.lines(); // no-mut: the first call advances the iterator
    let first = lines.next().is_some_and(|l| l.starts_with("lobstah "));
    let rest = lines.collect::<Vec<_>>();
    let rust = rest.len() == 3
        && rest.first().is_some_and(|l| l.starts_with("  commit:"))
        && rest.last().is_some_and(|l| l.starts_with("  rust:"));
    if !(first && rust) {
        return refuse("cli_run refuses a binary whose `version` output is not the Rust build's");
    }
    Ok(())
}

/// Refuse unless `bin` is the Rust build. Only `version` runs, never `run`. The result is cached per binary.
pub(crate) fn guard(sb: &Sandbox) -> Result<(), HarnessError> {
    let bin = fs::canonicalize(&sb.bin)?;
    if CHECKED.lock().is_ok_and(|c| c.contains(&bin)) {
        return Ok(());
    }
    let go = crate::go_bin()?.map(fs::canonicalize).transpose()?;
    let v = sb.cli(&["version"])?;
    decide(&bin, go.as_deref(), &v.stdout)?;
    CHECKED.lock().map(|mut c| c.push(bin)).ok(); // no-mut: the guard pushes
    Ok(())
}

impl Sandbox {
    /// Run `<binary> run ...` with stdin closed. `extra` holds `LOBSTAH_TASK_ID` for this call.
    ///
    /// The Go original runs a plain `run` as a shell command, so this refuses unless the binary is the Rust build.
    /// It refuses when `LOBSTAH_ACC_ORIGINAL=1`, when the binary is `LOBSTAH_ACC_GO_BIN`, and when `version` is not Rust's.
    /// The first argument must be `run`, and no other forbidden subcommand may appear.
    /// The Rust `run` lists, or types a chosen command into the pane of one task of this sandbox. stdin is closed, so it never asks.
    pub fn cli_run(&self, args: &[&str], extra: &[(&str, String)]) -> Result<Output, HarnessError> {
        if crate::original() {
            return refuse("cli_run is for the Rust binary only");
        }
        guard(self)?;
        if args.first() != Some(&"run") || args.iter().skip(1).any(|a| FORBIDDEN_SUBCOMMANDS.contains(a) && *a != "run")
        {
            return refuse("cli_run runs only `run`");
        }
        if extra.iter().any(|(k, _)| *k != "LOBSTAH_TASK_ID") || !self.bin.is_absolute() {
            return refuse("cli_run allows only LOBSTAH_TASK_ID and an absolute binary path");
        }
        let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        validate_env(&self.env, &self.root, &real_home, None)?;
        let name = unique_name();
        let (op, ep) = (self.root.join(format!("run-{name}.out")), self.root.join(format!("run-{name}.err")));
        let child = Command::new(&self.bin)
            .args(args)
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(extra.iter().map(|(k, v)| (k, v)))
            .current_dir(self.root.join("w"))
            .stdin(Stdio::null())
            .stdout(Stdio::from(File::create(&op)?))
            .stderr(Stdio::from(File::create(&ep)?))
            .spawn()?;
        let status = wait_for(child, LIMIT)?;
        let text = |p: &std::path::Path| fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
        Ok(Output { status, stdout: text(&op)?, stderr: text(&ep)? })
    }

    /// Run `<binary> keep ...` with stdin closed and, when `task_id` is given, `LOBSTAH_TASK_ID` set for this call.
    ///
    /// It refuses the Go binary like `cli_run`, and runs only `keep`.
    pub fn cli_keep(&self, args: &[&str], task_id: Option<&str>) -> Result<Output, HarnessError> {
        if crate::original() {
            return refuse("cli_keep is for the Rust binary only");
        }
        guard(self)?;
        if args.first() != Some(&"keep")
            || args.iter().any(|a| FORBIDDEN_SUBCOMMANDS.contains(a))
            || !self.bin.is_absolute()
        {
            return refuse("cli_keep runs only `keep` with an absolute binary path");
        }
        let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        validate_env(&self.env, &self.root, &real_home, None)?;
        let extra: Vec<(&str, &str)> = task_id.map(|id| ("LOBSTAH_TASK_ID", id)).into_iter().collect();
        let name = unique_name();
        let (op, ep) = (self.root.join(format!("keep-{name}.out")), self.root.join(format!("keep-{name}.err")));
        let child = Command::new(&self.bin)
            .args(args)
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(extra)
            .current_dir(self.root.join("w"))
            .stdin(Stdio::null())
            .stdout(Stdio::from(File::create(&op)?))
            .stderr(Stdio::from(File::create(&ep)?))
            .spawn()?;
        let status = wait_for(child, LIMIT)?;
        let text = |p: &std::path::Path| fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
        Ok(Output { status, stdout: text(&op)?, stderr: text(&ep)? })
    }

    /// Fails unless `path` is inside this sandbox. A test calls it before it gives a tasks root to the daemon.
    pub fn assert_inside(&self, path: &Path) -> Result<(), HarnessError> {
        if path.is_absolute() && path.starts_with(&self.root) && !path.components().any(|c| c.as_os_str() == "..") {
            Ok(())
        } else {
            refuse("a tasks root must be inside the sandbox")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::decide;
    use std::path::Path;

    const RUST: &str = "lobstah 0.1.0\n  commit: abc1234\n  built:  2026-12-14\n  rust:   1.90.0 linux/x86_64\n";
    const GO: &str = "lobstah 0.0.0-dev\n  commit: none\n  built:  unknown\n  go:     go1.26 linux/amd64\n";

    #[test]
    fn the_rust_build_passes() {
        assert!(decide(Path::new("/a/rs"), Some(Path::new("/b/go")), RUST).is_ok());
        assert!(decide(Path::new("/a/rs"), None, RUST).is_ok());
    }

    #[test]
    fn the_go_binary_path_is_refused() {
        let e = decide(Path::new("/b/go"), Some(Path::new("/b/go")), RUST).err().map(|e| e.0);
        assert!(e.is_some_and(|m| m.contains("original")));
    }

    #[test]
    fn a_version_that_is_not_rust_is_refused() {
        for v in [GO, "", "lobstah\n", "other 1\n", "lobstah 0.1.0\nextra\n", "lobstah 0.1.0\n"] {
            assert!(decide(Path::new("/a/x"), None, v).is_err(), "{v:?}");
        }
    }
}
