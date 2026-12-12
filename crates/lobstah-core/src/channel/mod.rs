//! The channel-neutral pure rules, with no network and no storage (`no_std`).
//!
//! 1. Outgoing text: `Outgoing` redacts on construction, and `split` cuts it by UTF-16 units (SPEC 81.4).
//! 2. Topic titles: `Title` redacts, adds the tick or wastebasket prefix and fits the name limit (SPEC 28).
//! 3. The kinds of an inbound message, the state icon, the command list and button labels.
//! 4. Commands, reply keys, display, handover, nudge, permission, plan, question and typing rules.

pub mod button;
pub(crate) mod command;
pub mod display;
pub mod handover;
pub mod icon;
pub mod ids;
mod keys;
pub mod menu;
pub mod nudge;
mod outgoing;
pub mod paths;
pub mod permission;
pub mod plan;
pub mod question;
pub mod questions;
pub mod route;
pub mod surface;
mod title;
pub mod typing;

pub use command::{Command, Name, parse_command, passes_to_claude};
pub use keys::{error_key, loose_reply_key, reply_key};
pub use outgoing::{MESSAGE_UNITS, Outgoing, split, utf16_len};
pub use title::{DELETED_PREFIX, DONE_PREFIX, Phase, TITLE_UNITS, Title};
