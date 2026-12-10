//! Where a task talks, and one message there. Both hold text ids only.

use super::ids::{AreaId, ChannelName, MessageId, ThreadId};

/// Where a task talks.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceRef {
    /// The channel that owns the surface.
    pub channel: ChannelName,
    /// The group chat or channel.
    pub area: AreaId,
    /// The topic or parent message inside the area.
    pub thread: ThreadId,
}

/// One message in a surface.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MessageRef {
    /// The surface that holds the message.
    pub surface: SurfaceRef,
    /// The message id inside the surface.
    pub id: MessageId,
}
