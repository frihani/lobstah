//! Lobstah: a local task and session manager for Claude Code.
//!
//! Layers, one way: `lobstah-domain` <- `lobstah-app` <- `lobstah-adapters` and the surfaces here.
//! See `docs/DESIGN.md`.

pub mod cli;
pub mod daemon;
pub mod hooks;
pub mod output;
pub mod paths;
pub mod rpc;
pub mod runtime;
pub mod secret;
pub mod timefmt;

// Placeholder until this crate uses the dependency. The workspace denies unused dependencies.
use lobstah_domain as _;

/// A scratch directory for tests, under `target/` because `/tmp` is a RAM disk on some hosts.
#[cfg(test)]
pub(crate) mod testdir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    pub struct TestDir(pub PathBuf);

    impl TestDir {
        pub fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Ordering::SeqCst);
            let name = format!("{}-{n}", std::process::id());
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp").join(name);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
