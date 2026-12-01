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

// Placeholders until this crate uses the dependencies. The workspace denies unused dependencies.
use lobstah_adapters as _;
use lobstah_app as _;
use lobstah_domain as _;
