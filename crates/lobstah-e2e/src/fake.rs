use crate::error::{HarnessError, refuse};
use crate::sandbox::{Sandbox, wait_for};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

/// Paths the second fake uses. The test creates `marker` to make the fake exit.
#[derive(Debug, Clone)]
pub struct ExitingFake {
    pub argv_log: PathBuf,
    pub parent_log: PathBuf,
    pub marker: PathBuf,
}

/// Shell lines that append the arguments to `log`, one per line, then `---`.
fn log_argv(log: &std::path::Path) -> String {
    format!(
        "{{ for a in \"$@\"; do printf '%s\\n' \"$a\" | /usr/bin/awk 'NR>1{{printf \"\\\\n\"}}{{printf \"%s\",$0}}END{{print \"\"}}'; done; echo '---'; }} >> '{}'\n",
        log.display()
    )
}

impl Sandbox {
    /// Write the fake `claude` at `LOBSTAH_CLAUDE_PATH`. It logs one argument per line, with a newline written as `\n`, then a `---` line, then waits for stdin to close.
    /// Returns the path of the argv log.
    pub fn install_fake_claude(&self) -> Result<PathBuf, HarnessError> {
        let log = self.root.join("claude-argv.log");
        let path = self.root.join("c").join("claude");
        if log.to_string_lossy().contains('\'') {
            return refuse("the sandbox path holds a single quote");
        }
        // It blocks on cat with no time limit. The sandbox drop kills the private tmux server, which ends it.
        let body = format!("#!/bin/sh\n{}exec /bin/cat > /dev/null\n", log_argv(&log));
        fs::write(&path, body)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        Ok(log)
    }

    /// Write a fake `claude` that records what its pane receives, one file per task folder name: `claude-input-<folder>.log`.
    ///
    /// It turns bracketed paste on first, as Claude Code does, so a paste arrives between `ESC[200~` and `ESC[201~`.
    /// It logs its arguments like the first fake, after a short wait that lets tmux see the mode. Returns the argv log path.
    pub fn install_recording_claude(&self) -> Result<PathBuf, HarnessError> {
        let log = self.root.join("claude-argv.log");
        let path = self.root.join("c").join("claude");
        if self.root.to_string_lossy().contains('\'') {
            return refuse("the sandbox path holds a single quote");
        }
        if self.root.to_string_lossy().contains(['"', '$', '`', '\\']) {
            return refuse("the sandbox path holds a shell character");
        }
        let input = format!("{}/claude-input-$(/usr/bin/basename \"$PWD\").log", self.root.display());
        let body = format!(
            "#!/bin/sh\nprintf '\\033[?2004h'\n/bin/sleep 0.3\n{}exec /bin/cat >> \"{}\"\n",
            log_argv(&log),
            input
        );
        fs::write(&path, body)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        Ok(log)
    }

    /// Like `install_recording_claude`, with the pane in raw mode first, as Claude Code does.
    ///
    /// Raw mode turns off signals, so Ctrl-C arrives as the byte 0x03 and is logged instead of ending the fake.
    pub fn install_raw_recording_claude(&self) -> Result<PathBuf, HarnessError> {
        let log = self.install_recording_claude()?;
        let path = self.root.join("c").join("claude");
        let body = fs::read_to_string(&path)?.replacen(
            "printf '\\033[?2004h'\n",
            "/bin/stty raw -echo\nprintf '\\033[?2004h'\n",
            1,
        );
        fs::write(&path, body)?;
        Ok(log)
    }

    /// The bytes the pane of the task in folder `w/<folder>` received, or empty. Written by `install_recording_claude`.
    pub fn pane_input(&self, folder: &str) -> Vec<u8> {
        if !folder.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Vec::new();
        }
        fs::read(self.root.join(format!("claude-input-{folder}.log"))).unwrap_or_default()
    }

    /// Write a second fake `claude`. It logs its arguments like the first, then logs its parent command line.
    /// It then polls for the marker file and exits with `code`. It writes only inside the sandbox.
    pub fn install_exiting_claude(&self, code: u8) -> Result<ExitingFake, HarnessError> {
        let fake = ExitingFake {
            argv_log: self.root.join("claude-argv.log"),
            parent_log: self.root.join("claude-parent.log"),
            marker: self.root.join("claude-exit.marker"),
        };
        let path = self.root.join("c").join("claude");
        if self.root.to_string_lossy().contains('\'') {
            return refuse("the sandbox path holds a single quote");
        }
        // `ps -ww` shows the whole line on Linux procps and BSD ps; BSD cuts it when output is not a terminal.
        // The poll stops after 3000 tries of 0.1 second, so a killed test process cannot leave it running.
        let body = format!(
            "#!/bin/sh\n{}/bin/ps -ww -o args= -p $PPID >> '{}'\nn=0\nwhile [ ! -e '{}' ]; do n=$((n+1)); [ $n -gt 3000 ] && exit 1; /bin/sleep 0.1; done\nexit {code}\n",
            log_argv(&fake.argv_log),
            fake.parent_log.display(),
            fake.marker.display()
        );
        fs::write(&path, body)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        Ok(fake)
    }

    /// Run `<binary> hook` with one JSON payload on stdin and the three hook variables.
    pub fn hook(&self, task_id: &str, runtime_id: &str, payload: &Value) -> Result<Option<i32>, HarnessError> {
        self.hook_with(&self.bin, task_id, runtime_id, payload)
    }

    /// Like `hook`, and returns what the command printed on stdout. `name` makes the log file name unique.
    pub fn hook_stdout(
        &self,
        name: &str,
        task_id: &str,
        runtime_id: &str,
        payload: &Value,
    ) -> Result<(Option<i32>, String), HarnessError> {
        if !self.ready.load(std::sync::atomic::Ordering::SeqCst) {
            return refuse("not ready: no daemon has answered daemon.ping");
        }
        self.hook_stdout_offline(name, task_id, runtime_id, payload)
    }

    /// Like `hook_stdout`, with no check that a daemon answered. For a hook run while the daemon is down.
    pub fn hook_stdout_offline(
        &self,
        name: &str,
        task_id: &str,
        runtime_id: &str,
        payload: &Value,
    ) -> Result<(Option<i32>, String), HarnessError> {
        let extra = [
            ("LOBSTAH_SOCKET", self.socket.to_string_lossy().into_owned()),
            ("LOBSTAH_TASK_ID", task_id.to_owned()),
            ("LOBSTAH_RUNTIME_ID", runtime_id.to_owned()),
        ];
        let path = self.root.join(format!("hook-{name}.out"));
        let (_, err) = self.log_files("hook")?;
        let out = fs::File::create(&path)?;
        // no-mut: stdin.take needs &mut
        let mut child =
            self.spawn_with(&self.bin, &["hook"], &extra, Stdio::piped(), Stdio::from(out), Stdio::from(err))?; // no-mut: stdin.take
        if let Some(mut stdin) = child.stdin.take() {
            // no-mut: write_all needs &mut
            stdin.write_all(payload.to_string().as_bytes())?;
        }
        let code = wait_for(child, Duration::from_secs(60))?;
        Ok((code, fs::read_to_string(&path)?))
    }

    /// Like `hook`, with another binary.
    pub fn hook_with(
        &self,
        bin: &std::path::Path,
        task_id: &str,
        runtime_id: &str,
        payload: &Value,
    ) -> Result<Option<i32>, HarnessError> {
        if !self.ready.load(std::sync::atomic::Ordering::SeqCst) {
            return refuse("not ready: no daemon has answered daemon.ping");
        }
        let extra = [
            ("LOBSTAH_SOCKET", self.socket.to_string_lossy().into_owned()),
            ("LOBSTAH_TASK_ID", task_id.to_owned()),
            ("LOBSTAH_RUNTIME_ID", runtime_id.to_owned()),
        ];
        let (out, err) = self.log_files("hook")?;
        let mut child = self.spawn_with(bin, &["hook"], &extra, Stdio::piped(), Stdio::from(out), Stdio::from(err))?; // no-mut: stdin.take
        if let Some(mut stdin) = child.stdin.take() {
            // no-mut: write_all needs &mut
            stdin.write_all(payload.to_string().as_bytes())?;
        }
        wait_for(child, Duration::from_secs(20))
    }
}
