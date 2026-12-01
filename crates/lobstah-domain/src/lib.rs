//! Task identity and state rules.
//!
//! This crate is `no_std` because it holds pure rules. The compiler keeps IO,
//! the clock, the environment and threads out of it.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod task;
