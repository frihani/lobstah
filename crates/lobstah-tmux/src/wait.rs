//! The bounded wait for a child process, shared by the paste and client calls.

use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant};

/// Waits for the child to exit. Past `limit`, or on a wait error, kills it and returns `None`.
pub(crate) fn wait_for_exit(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let start = Instant::now(); // no-mut: the deadline is fixed
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
