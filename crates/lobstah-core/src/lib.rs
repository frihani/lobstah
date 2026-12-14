//! Task identity and state rules.
//!
//! This crate is `no_std` because it holds pure rules. The compiler keeps IO,
//! the clock, the environment and threads out of it.

#![no_std]

// The crate uses `alloc` for strings and collections when it needs them.
extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod agent;
pub mod bang;
pub mod bet;
pub mod channel;
pub mod config;
pub mod derive;
pub mod folder;
pub mod ids;
pub mod input;
pub mod naming;
pub mod pointers;
pub mod presence;
pub mod recover;
pub mod recur;
pub mod redact;
pub mod reminder;
pub mod search;
pub mod state;
pub mod task;
pub mod taskmd;
