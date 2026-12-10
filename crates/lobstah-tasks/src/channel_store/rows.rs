//! The row types of the channel store port. They hold text ids, so no channel shows through.

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::ids::{AreaId, ChannelName, ThreadId};
use lobstah_core::channel::surface::SurfaceRef;

/// Where an outbox row goes. A missing area or thread means the top level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The channel that sends the row.
    pub channel: ChannelName,
    /// The group chat or channel, if any.
    pub area: Option<AreaId>,
    /// The thread inside the area, if any.
    pub thread: Option<ThreadId>,
}

/// The surface row of a task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceRow {
    /// Where the surface is. It names the channel.
    pub surface: SurfaceRef,
    /// The title the channel confirmed.
    pub title: String,
    /// True when the surface is closed.
    pub closed: bool,
    /// Unix ms when the surface was created.
    pub created_at: i64,
    /// The earliest Unix ms a gone surface may be replaced. Negative: not until a send or edit is confirmed.
    pub recreate_ok_at: i64,
}

/// An open surface whose stored icon differs from the icon its task wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconDue {
    /// The task of the surface.
    pub task_id: String,
    /// Where the surface is.
    pub surface: SurfaceRef,
    /// The icon the task wants.
    pub icon: Icon,
    /// True when the stored icon is not known.
    pub unknown: bool,
}

/// One queued outbox row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    /// The row id.
    pub id: i64,
    /// Empty for a farewell row: it has no task.
    pub task_id: String,
    /// The area of a farewell or direct row. Absent for the others.
    pub area: Option<AreaId>,
    /// The thread of a farewell or direct row. Absent for the others.
    pub thread: Option<ThreadId>,
    /// The calls of a farewell row that are done.
    pub step: u32,
    /// The id of the first chunk of the message.
    pub group_id: i64,
    /// The row kind, such as `message`.
    pub kind: String,
    /// The redacted text.
    pub text: String,
    /// True when the message should notify the user.
    pub alert: bool,
    /// The failed attempts so far.
    pub attempts: u32,
    /// Unix ms when the row was queued.
    pub created_at: i64,
}

/// What to queue for one message of a task.
#[derive(Clone, Copy, Debug)]
pub struct NewRows<'a> {
    /// The row kind, such as `message`.
    pub kind: &'a str,
    /// One row per chunk, in order.
    pub chunks: &'a [Outgoing],
    /// The event key. A second enqueue with the same key in the channel queues nothing.
    pub key: Option<&'a str>,
    /// True when the message should notify the user.
    pub alert: bool,
}

/// What an enqueue did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Enqueued {
    /// Ids of the new rows. Empty when the event key was already used.
    pub ids: Vec<i64>,
    /// Ids of the rows of the oldest messages dropped to keep the cap.
    pub dropped: Vec<i64>,
}

/// The keyboard and card of one outbox row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowCard {
    /// The local card id.
    pub card_id: i64,
    /// Compact keyboard JSON.
    pub keyboard: String,
}
