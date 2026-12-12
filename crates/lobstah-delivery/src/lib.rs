//! The neutral delivery contract. A channel adapter implements `Channel` and `Inbound`.
//! The flows in `lobstah-chat` call only these traits, so no name here belongs to one platform.
//!
//! This crate depends on `lobstah-core` only. It has no SQL and no HTTP.

mod channel;
mod error;
mod inbound;
mod limits;
mod types;

pub use channel::Channel;
pub use error::DeliveryError;
pub use inbound::Inbound;
pub use limits::Limits;
pub use lobstah_core::channel::icon::Icon;
pub use lobstah_core::channel::ids::{
    ActionId, AreaId, ChannelName, IdError, MAX_ACTION_ID_BYTES, MAX_ID_BYTES, MessageId, ThreadId, UserRef,
};
pub use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
pub use types::{
    Batch, Button, Card, CommandSpec, FileRef, IconSet, InEvent, InKind, Outbound, SkipWhy, Skipped, Urgency,
};

#[cfg(test)]
mod tests;
