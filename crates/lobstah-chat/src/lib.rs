//! The chat flows. They run against the `lobstah-delivery` contract and never see a wire.
//!
//! Cards, commands, the mirror, the sweeps and the sender loops will live here.
//! This crate may use core, tasks and delivery. It never uses an adapter, the database or tmux.

// The crate is empty for now. These lines mark the declared dependencies as used.
use lobstah_core as _;
use lobstah_delivery as _;
use lobstah_tasks as _;
