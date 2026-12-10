//! The channel store port: surfaces, the channel cursor, icons, the outbox and the seen keys.
//!
//! Every call names its channel, directly or through a `SurfaceRef` or a [`Target`]. Ids are text types.

mod cards;
mod interaction_ends;
mod interactions;
mod outbox;
mod rows;
mod state;
mod surfaces;

pub use cards::{CardRow, ChannelCards};
pub use interaction_ends::ChannelInteractionEnds;
pub use interactions::{ChannelInteractions, InteractionRow, NewInteraction};
pub use outbox::ChannelOutbox;
pub use rows::{Enqueued, IconDue, NewRows, OutboxRow, RowCard, SurfaceRow, Target};
pub use state::ChannelState;
pub use surfaces::ChannelSurfaces;

/// The whole channel store: surfaces, state, the outbox, cards and interactions.
pub trait ChannelStore:
    ChannelSurfaces + ChannelState + ChannelOutbox + ChannelCards + ChannelInteractions + ChannelInteractionEnds
{
}

impl<T> ChannelStore for T where
    T: ChannelSurfaces + ChannelState + ChannelOutbox + ChannelCards + ChannelInteractions + ChannelInteractionEnds
{
}
