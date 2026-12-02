//! Everything about Claude: the settings file, the hook command and the session wrapper.

pub mod hooks;
pub mod runtime;
pub mod settings;
#[cfg(test)]
pub(crate) mod testdir;
