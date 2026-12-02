//! Black-box acceptance harness. The binary under test starts only in `Sandbox::spawn`, tmux only in `tmux_run`, and `/bin/kill` only to stop the daemon.
//!
//! `tmux_run` takes `list-sessions` and `kill-server` with no arguments, `has-session -t <target>`, `kill-session -t <target>`, and `capture-pane -t <target>` with an optional `-p`.
//! A target is one or more letters, digits, `.`, `_`, `:` or `-`, and does not start with `-`.

mod daemon;
mod error;
mod fake;
mod rpc;
mod sandbox;
mod tmux;

pub use daemon::Daemon;
pub use error::HarnessError;
pub use fake::ExitingFake;
pub use rpc::RpcError;
pub use sandbox::{
    ENV_KEYS, FORBIDDEN_SUBCOMMANDS, MAX_SOCKET_BYTES, Output, Sandbox, forbidden_bases, refuse_base, unique_name,
    validate_env,
};
pub use tmux::{TMUX_SUBCOMMANDS, TmuxRefusal, tmux_check, tmux_run};

/// True when the binary under test is the original program (`LOBSTAH_ACC_ORIGINAL=1`). The test process reads it. The binary never sees it.
pub fn original() -> bool {
    std::env::var("LOBSTAH_ACC_ORIGINAL").is_ok_and(|v| v == "1")
}
