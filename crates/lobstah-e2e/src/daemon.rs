use crate::error::{HarnessError, refuse};
use crate::sandbox::{Sandbox, wait_for};
use serde_json::{Value, json};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const READY_LIMIT: Duration = Duration::from_secs(10);
const STOP_LIMIT: Duration = Duration::from_secs(5);

/// Send SIGTERM only while the child is unreaped, so the pid is still ours.
fn term(child: &mut Child) {
    // no-mut: try_wait needs &mut
    if matches!(child.try_wait(), Ok(None)) {
        let _ = Command::new("/bin/kill")
            .args(["-TERM", &child.id().to_string()])
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// A running daemon. Drop stops it.
#[derive(Debug)]
pub struct Daemon<'a> {
    sandbox: &'a Sandbox,
    child: Mutex<Option<Child>>,
    pid: u32,
}

impl<'a> Daemon<'a> {
    /// Start `daemon` and wait for a successful `daemon.ping`.
    pub fn start(sandbox: &'a Sandbox) -> Result<Self, HarnessError> {
        Self::start_with(sandbox, &sandbox.bin)
    }

    /// Like `start`, with another binary run in this sandbox.
    pub fn start_with(sandbox: &'a Sandbox, bin: &std::path::Path) -> Result<Self, HarnessError> {
        Self::start_env(sandbox, bin, &[])
    }

    /// Like `start`, with `LOBSTAH_IDLE_STOP_SECS` set to `secs`. Only the daemon reads it (the idle stop threshold).
    pub fn start_idle_secs(sandbox: &'a Sandbox, secs: u64) -> Result<Self, HarnessError> {
        Self::start_env(sandbox, &sandbox.bin, &[("LOBSTAH_IDLE_STOP_SECS", secs.to_string())])
    }

    fn start_env(sandbox: &'a Sandbox, bin: &std::path::Path, extra: &[(&str, String)]) -> Result<Self, HarnessError> {
        let (out, err) = sandbox.log_files("daemon")?;
        let child = sandbox.spawn_with(bin, &["daemon"], extra, Stdio::null(), Stdio::from(out), Stdio::from(err))?;
        let pid = child.id();
        let daemon = Self { sandbox, child: Mutex::new(Some(child)), pid };
        let start = Instant::now();
        while start.elapsed() < READY_LIMIT {
            if daemon.exited()? {
                return refuse("the daemon exited before it answered daemon.ping");
            }
            if sandbox.rpc("daemon.ping", &json!({})).is_ok() {
                sandbox.ready.store(true, Ordering::SeqCst);
                return Ok(daemon);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        refuse("the daemon did not answer daemon.ping within 10 seconds")
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn ping(&self) -> Result<Value, crate::RpcError> {
        self.sandbox.rpc("daemon.ping", &json!({}))
    }

    fn exited(&self) -> Result<bool, HarnessError> {
        let mut guard = self.child.lock().map_err(|_| HarnessError("lock".to_owned()))?; // no-mut: try_wait needs &mut
        Ok(match guard.as_mut() {
            Some(c) => c.try_wait()?.is_some(),
            None => true,
        })
    }

    /// SIGTERM, wait up to 5 seconds, then SIGKILL. Returns the exit code.
    pub fn stop(&self) -> Result<Option<i32>, HarnessError> {
        self.sandbox.ready.store(false, Ordering::SeqCst);
        let taken = self.child.lock().map_err(|_| HarnessError("lock".to_owned()))?.take();
        // no-mut: term needs &mut
        let Some(mut child) = taken else {
            return Ok(None);
        };
        term(&mut child);
        wait_for(child, STOP_LIMIT)
    }
}

impl Drop for Daemon<'_> {
    fn drop(&mut self) {
        self.sandbox.ready.store(false, Ordering::SeqCst);
        let taken = self.child.lock().ok().and_then(|mut g| g.take()); // no-mut: take needs &mut
        if let Some(mut child) = taken {
            // no-mut: try_wait, kill and wait need &mut
            term(&mut child);
            let start = Instant::now();
            while start.elapsed() < STOP_LIMIT && matches!(child.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(20));
            }
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}
