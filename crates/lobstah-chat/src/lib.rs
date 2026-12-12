//! The chat flows. They run against the `lobstah-delivery` contract and never see a wire.
//!
//! The sender loop of one channel is in `sender`, the poll loop in `inbound`. The card flows (permission, question, plan, run menu, reopen) and the card end are in `cards`. The slash commands are in `commands`. The other flows, the mirror and the sweeps will follow.
//! This crate may use core, tasks and delivery. It never uses an adapter, the database or tmux.

pub mod cards;
pub mod commands;
pub mod fanout;
pub mod inbound;
pub mod sender;

#[cfg(test)]
mod fanout_tests;
