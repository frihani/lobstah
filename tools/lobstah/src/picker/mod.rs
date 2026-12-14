//! The interactive task pickers. The text helpers, the filter and the marked snippets are pure:
//! they read no environment, no clock and no terminal. Counts are runes, not cell widths.
//! `select` is the numbered line selector and `tty` is the terminal layer.

pub mod attach;
mod deep;
mod delete;
pub mod entry;
pub mod filter;
pub mod keys;
pub mod layout;
pub mod markdown;
pub mod marked;
pub mod preview;
mod rename;
pub mod render;
pub mod run;
pub mod select;
pub mod state;
pub mod text;
pub mod tty;

#[cfg(test)]
pub(crate) mod testkit;
