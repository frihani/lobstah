use crate::error::{HarnessError, refuse};
use crate::sandbox::{FORBIDDEN_SUBCOMMANDS, Output, Sandbox, unique_name, validate_env, wait_for};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(20);

impl Sandbox {
    /// Run `<binary> run ...` with stdin closed. `extra` holds `LOBSTAH_TASK_ID` for this call.
    ///
    /// The first argument must be `run`, and no other forbidden subcommand may appear.
    /// The Rust `run` lists, or types a chosen command into the pane of one task of this sandbox. stdin is closed, so it never asks.
    pub fn cli_run(&self, args: &[&str], extra: &[(&str, String)]) -> Result<Output, HarnessError> {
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
    /// It runs only `keep`.
    pub fn cli_keep(&self, args: &[&str], task_id: Option<&str>) -> Result<Output, HarnessError> {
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
