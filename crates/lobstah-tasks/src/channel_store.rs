//! The channel store port: surfaces, the channel cursor, icons, the outbox and the seen keys.
//!
//! Every call names its channel, directly or through a `SurfaceRef` or a [`Target`]. Ids are text types.

mod outbox;
mod rows;
mod state;
mod surfaces;

pub use outbox::ChannelOutbox;
pub use rows::{Enqueued, IconDue, NewRows, OutboxRow, RowCard, SurfaceRow, Target};
pub use state::ChannelState;
pub use surfaces::ChannelSurfaces;

/// The whole channel store: surfaces, state and the outbox.
pub trait ChannelStore: ChannelSurfaces + ChannelState + ChannelOutbox {}

impl<T: ChannelSurfaces + ChannelState + ChannelOutbox> ChannelStore for T {}
