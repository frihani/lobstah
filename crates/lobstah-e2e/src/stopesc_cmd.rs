use crate::error::{HarnessError, refuse};
use crate::run_cmd::guard;
use crate::sandbox::{FORBIDDEN_SUBCOMMANDS, Output, Sandbox, unique_name, validate_env, wait_for};
use std::fs::{self, File};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

/// `esc` waits up to 5 seconds for the turn, and the fallback restarts the session.
const LIMIT: Duration = Duration::from_secs(25);

/// The first argument must be `stop` or `esc`, and no forbidden subcommand may appear.
fn args_ok(args: &[&str]) -> bool {
    matches!(args.first(), Some(&"stop" | &"esc")) && !args.iter().any(|a| FORBIDDEN_SUBCOMMANDS.contains(a))
}

impl Sandbox {
    /// Run `<binary> stop ...` or `<binary> esc ...` with stdin closed and, when `task_id` is given, `LOBSTAH_TASK_ID` set.
    ///
    /// These commands end a session or press a key in a pane. The Go original has them too, with other rules,
    /// so this refuses unless the binary is the Rust build (path and `version` output, as for `cli_run`).
    pub fn cli_stopesc(&self, args: &[&str], task_id: Option<&str>) -> Result<Output, HarnessError> {
        if crate::original() {
            return refuse("cli_stopesc is for the Rust binary only");
        }
        guard(self)?;
        if !args_ok(args) || !self.bin.is_absolute() {
            return refuse("cli_stopesc runs only `stop` or `esc` with an absolute binary path");
        }
        let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        validate_env(&self.env, &self.root, &real_home, None)?;
        let extra: Vec<(&str, &str)> = task_id.map(|id| ("LOBSTAH_TASK_ID", id)).into_iter().collect();
        let name = unique_name();
        let (op, ep) = (self.root.join(format!("se-{name}.out")), self.root.join(format!("se-{name}.err")));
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
}

#[cfg(test)]
mod tests {
    use super::args_ok;

    #[test]
    fn only_stop_and_esc_pass() {
        assert!(args_ok(&["stop"]) && args_ok(&["esc", "--json", "x"]));
        for bad in [&[][..], &["run"], &["stop", "run"], &["esc", "doctor"], &["done"], &["x", "stop"]] {
            assert!(!args_ok(bad), "{bad:?}");
        }
    }
}
