//! SQLite store, tmux, Claude launcher, Telegram and service text. Adapters for the ports in `lobstah-app`.

pub mod claude;
pub mod service;
pub mod store;
pub mod telegram;
pub mod tmux;

// Placeholder until this crate uses the dependency. The workspace denies unused dependencies.
use lobstah_domain as _;
