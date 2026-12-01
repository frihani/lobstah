use crate::error::{HarnessError, refuse};
use crate::sandbox::{Sandbox, wait_for};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

impl Sandbox {
    /// Write the fake `claude` at `LOBSTAH_CLAUDE_PATH`. It logs one argument per line, with a newline written as `\n`, then a `---` line, then waits for stdin to close.
    /// Returns the path of the argv log.
    pub fn install_fake_claude(&self) -> Result<PathBuf, HarnessError> {
        let log = self.root.join("claude-argv.log");
        let path = self.root.join("c").join("claude");
        if log.to_string_lossy().contains('\'') {
            return refuse("the sandbox path holds a single quote");
        }
        let body = format!(
            "#!/bin/sh\n{{ for a in \"$@\"; do printf '%s\\n' \"$a\" | /usr/bin/awk 'NR>1{{printf \"\\\\n\"}}{{printf \"%s\",$0}}END{{print \"\"}}'; done; echo '---'; }} >> '{}'\nexec /bin/cat > /dev/null\n",
            log.display()
        );
        fs::write(&path, body)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        Ok(log)
    }

    /// Run `<binary> hook` with one JSON payload on stdin and the three hook variables.
    pub fn hook(&self, task_id: &str, runtime_id: &str, payload: &Value) -> Result<Option<i32>, HarnessError> {
        if !self.ready.load(std::sync::atomic::Ordering::SeqCst) {
            return refuse("not ready: no daemon has answered daemon.ping");
        }
        let extra = [
            ("LOBSTAH_SOCKET", self.socket.to_string_lossy().into_owned()),
            ("LOBSTAH_TASK_ID", task_id.to_owned()),
            ("LOBSTAH_RUNTIME_ID", runtime_id.to_owned()),
        ];
        let (out, err) = self.log_files("hook")?;
        let mut child = self.spawn_with(&["hook"], &extra, Stdio::piped(), Stdio::from(out), Stdio::from(err))?; // no-mut: stdin.take
        if let Some(mut stdin) = child.stdin.take() {
            // no-mut: write_all needs &mut
            stdin.write_all(payload.to_string().as_bytes())?;
        }
        wait_for(child, Duration::from_secs(20))
    }
}
