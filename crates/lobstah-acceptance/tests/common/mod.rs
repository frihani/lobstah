#![expect(clippy::unwrap_used, reason = "test helpers may unwrap")]

use lobstah_acceptance::{Daemon, Sandbox};
use std::io::Write;
use std::path::PathBuf;

/// Base directory for sandboxes. `LOBSTAH_ACC_DIR` overrides the cargo test directory.
pub fn base() -> PathBuf {
    std::env::var_os("LOBSTAH_ACC_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("acc"))
}

/// The binary under test, or `None` with a message when `LOBSTAH_BIN` is unset.
pub fn bin() -> Option<PathBuf> {
    let found = std::env::var_os("LOBSTAH_BIN").map(PathBuf::from);
    if found.is_none() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_BIN is not set\n");
    }
    found
}

/// A fresh sandbox for the binary under test.
pub fn sandbox(bin: &std::path::Path) -> Sandbox {
    Sandbox::create(&base(), bin).unwrap()
}

pub fn started(sb: &Sandbox) -> Daemon<'_> {
    Daemon::start(sb).unwrap()
}
