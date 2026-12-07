//! Black-box acceptance harness. A lobstah binary starts only in `Sandbox::spawn_with`, tmux only in `tmux_run`, `/bin/kill` only to stop the daemon, and `Sandbox::setup` runs `setup` with a fake service manager.
//!
//! `tmux_run` takes `list-sessions` and `kill-server` with no arguments, `show-options -g` or `-s` and `list-keys -T prefix` (read only), `has-session -t <target>`, `kill-session -t <target>`, and `capture-pane -t <target>` with an optional `-p`.
//! A target is one or more letters, digits, `.`, `_`, `:` or `-`, and does not start with `-`.

mod cli_free;
mod daemon;
mod doctor;
mod error;
mod fake;
mod fake_bot;
mod photo_cmd;
mod rpc;
mod run_cmd;
mod sandbox;
mod service;
mod stopesc_cmd;
mod tmux;

pub use daemon::Daemon;
pub use doctor::DoctorOpts;
pub use error::HarnessError;
pub use fake::ExitingFake;
pub use fake_bot::{Call, FakeBot, Reply};
pub use rpc::RpcError;
pub use sandbox::{
    CLOSED_API_BASE, ENV_KEYS, FORBIDDEN_SUBCOMMANDS, MAX_SOCKET_BYTES, Output, Sandbox, forbidden_bases, refuse_base,
    unique_name, validate_env,
};
pub use service::{ServiceBox, SetupOpts};
pub use tmux::{TMUX_SUBCOMMANDS, TmuxRefusal, tmux_check, tmux_run};

/// True when the binary under test is the original program (`LOBSTAH_ACC_ORIGINAL=1`). The test process reads it. The binary never sees it.
pub fn original() -> bool {
    std::env::var("LOBSTAH_ACC_ORIGINAL").is_ok_and(|v| v == "1")
}

/// Check the path of the original binary. It must be absolute and name a file.
pub fn check_go_bin(path: &std::path::Path) -> Result<(), HarnessError> {
    if !path.is_absolute() {
        return error::refuse("LOBSTAH_ACC_GO_BIN must be an absolute path");
    }
    if !path.is_file() {
        return error::refuse("LOBSTAH_ACC_GO_BIN does not name a file");
    }
    Ok(())
}

/// The original binary that builds source databases (`LOBSTAH_ACC_GO_BIN`), or `None` when it is unset.
pub fn go_bin() -> Result<Option<std::path::PathBuf>, HarnessError> {
    let Some(path) = std::env::var_os("LOBSTAH_ACC_GO_BIN").map(std::path::PathBuf::from) else {
        return Ok(None);
    };
    check_go_bin(&path)?;
    Ok(Some(path))
}
