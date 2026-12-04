use crate::error::HarnessError;
use crate::sandbox::{Output, Sandbox, unique_name, wait_for};
use std::fs::{self, File};
use std::io::Write;
use std::process::Stdio;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(20);

impl Sandbox {
    /// Run the CLI with stdin closed and no check that a daemon runs.
    /// `extra` holds hook variables for this call, such as `LOBSTAH_TASK_ID`.
    pub fn cli_free(&self, args: &[&str], extra: &[(&str, String)]) -> Result<Output, HarnessError> {
        let name = unique_name();
        let (op, ep) = (self.root.join(format!("free-{name}.out")), self.root.join(format!("free-{name}.err")));
        let child = self.spawn_with(
            &self.bin,
            args,
            extra,
            Stdio::null(),
            Stdio::from(File::create(&op)?),
            Stdio::from(File::create(&ep)?),
        )?;
        let status = wait_for(child, LIMIT)?;
        let text = |p: &std::path::Path| fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
        Ok(Output { status, stdout: text(&op)?, stderr: text(&ep)? })
    }

    /// Like `cli_free`, with `input` written to stdin and then stdin closed.
    pub fn cli_free_input(&self, args: &[&str], extra: &[(&str, String)], input: &str) -> Result<Output, HarnessError> {
        let name = unique_name();
        let (op, ep) = (self.root.join(format!("free-{name}.out")), self.root.join(format!("free-{name}.err")));
        // no-mut: stdin.take needs &mut
        let mut child = self.spawn_with(
            &self.bin,
            args,
            extra,
            Stdio::piped(),
            Stdio::from(File::create(&op)?),
            Stdio::from(File::create(&ep)?),
        )?;
        // no-mut: write_all needs &mut. The command may exit before it reads, so a write error is fine.
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        let status = wait_for(child, LIMIT)?;
        let text = |p: &std::path::Path| fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned());
        Ok(Output { status, stdout: text(&op)?, stderr: text(&ep)? })
    }
}
