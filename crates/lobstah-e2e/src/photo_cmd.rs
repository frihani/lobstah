use crate::error::{HarnessError, refuse};
use crate::run_cmd::guard;
use crate::sandbox::{FORBIDDEN_SUBCOMMANDS, Output, Sandbox, unique_name, validate_env, wait_for};
use std::fs::{self, File};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(30);

impl Sandbox {
    /// Run `<binary> send-photo ...` with stdin closed, in the `w` folder of the sandbox. When `task_id` is given,
    /// `LOBSTAH_TASK_ID` is set for this call. It refuses the Go binary and runs only `send-photo`.
    pub fn cli_send_photo(&self, args: &[&str], task_id: Option<&str>) -> Result<Output, HarnessError> {
        if crate::original() {
            return refuse("cli_send_photo is for the Rust binary only");
        }
        guard(self)?;
        if args.first() != Some(&"send-photo")
            || args.iter().any(|a| FORBIDDEN_SUBCOMMANDS.contains(a))
            || !self.bin.is_absolute()
        {
            return refuse("cli_send_photo runs only `send-photo` with an absolute binary path");
        }
        let real_home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        validate_env(&self.env, &self.root, &real_home, None)?;
        let extra: Vec<(&str, &str)> = task_id.map(|id| ("LOBSTAH_TASK_ID", id)).into_iter().collect();
        let name = unique_name();
        let (op, ep) = (self.root.join(format!("photo-{name}.out")), self.root.join(format!("photo-{name}.err")));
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
