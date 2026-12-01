//! SQLite store, tmux, Claude launcher, Telegram and service text. Adapters for the ports in `lobstah-app`.

pub mod claude;
pub mod service;
pub mod store;
pub mod telegram;
pub mod tmux;

// No port exists yet. This keeps the dependency direction declared and checked.
// Both lines are placeholders until this crate uses its dependencies, because the workspace denies unused dependencies.
use lobstah_app as _;
use lobstah_domain as _;
