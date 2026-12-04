//! Task identity and state rules.
//!
//! This crate is `no_std` because it holds pure rules. The compiler keeps IO,
//! the clock, the environment and threads out of it.

#![no_std]

// The crate uses `alloc` for strings and collections when it needs them.
extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod derive;
pub mod ids;
pub mod naming;
pub mod recover;
pub mod state;
pub mod task;
