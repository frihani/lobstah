//! Black-box acceptance harness. Every process goes through `Sandbox::spawn`.

mod daemon;
mod error;
mod rpc;
mod sandbox;

pub use daemon::Daemon;
pub use error::HarnessError;
pub use rpc::RpcError;
pub use sandbox::{
    ENV_KEYS, FORBIDDEN_SUBCOMMANDS, MAX_SOCKET_BYTES, Output, Sandbox, forbidden_bases, refuse_base, unique_name,
    validate_env,
};
