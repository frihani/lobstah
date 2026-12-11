//! The store seam of the sender loop: small traits, so a test needs no database and the tool maps them to the
//! `ChannelStore` port of `lobstah-tasks`.
//!
//! The port has six traits, text ids, `AppError` and kind names in text. The loop needs a dozen calls over one
//! channel, plain numbers and a parsed card. The tool implements these traits over the port for its channel.

use std::time::Duration;

use lobstah_core::channel::Phase;
use lobstah_delivery::{Card, MessageRef, SurfaceRef};
use lobstah_tasks::SurfaceRow;

/// A store read or write failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreFault;

/// What one queued row asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// Send text to the task surface.
    Message,
    /// Make the surface show this title in this phase.
    Surface(Phase),
    /// The farewell of a deleted task. The row holds the place and no task.
    Farewell,
}

impl RowKind {
    /// The kind name the store keeps in the `kind` column. The names are fixed by the stored rows.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Surface(Phase::Active) => "topic_active",
            Self::Surface(Phase::Done) => "topic_done",
            Self::Surface(Phase::Archived) => "topic_archived",
            Self::Farewell => "farewell",
        }
    }

    /// The kind of a stored name, or `None` for a name this loop does not know.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "message" => Self::Message,
            "topic_active" => Self::Surface(Phase::Active),
            "topic_done" => Self::Surface(Phase::Done),
            "topic_archived" => Self::Surface(Phase::Archived),
            "farewell" => Self::Farewell,
            _ => return None,
        })
    }
}

/// One queued row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutRow {
    /// The row id.
    pub id: i64,
    /// Empty for a farewell row and a direct reply: they have no task.
    pub task_id: String,
    /// Where a farewell row or a direct reply goes. `None` for the others, and for a place that cannot be built.
    pub place: Option<SurfaceRef>,
    /// The calls of a farewell row that are done: 0 message, 1 retitle, 2 close.
    pub step: u32,
    /// The id of the first chunk of the message. A drop removes the whole group.
    pub group_id: i64,
    /// What the row asks for.
    pub kind: RowKind,
    /// The redacted text, or the raw title of a surface row.
    pub text: String,
    /// The message should notify the user.
    pub alert: bool,
    /// The failed attempts so far.
    pub attempts: u32,
    /// Unix ms when the row was queued.
    pub created_at_ms: i64,
}

/// The card of a direct row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardSend {
    /// The local card id. A negative id names an interaction card, as the store defines it.
    pub card_id: i64,
    /// The buttons. `None` when the stored buttons do not parse: the row goes out as text and its message id is not recorded. A card with no rows is plain text, and its message id is recorded.
    pub card: Option<Card>,
}

/// The outbox of one channel.
pub trait OutboxStore {
    /// The oldest queued row of each task whose next try is due, in id order.
    ///
    /// # Errors
    /// Fails when the store cannot be read.
    fn heads_due(&self, now_ms: i64) -> Result<Vec<OutRow>, StoreFault>;
    /// The earliest next try among those rows.
    ///
    /// # Errors
    /// Fails when the store cannot be read.
    fn next_due(&self) -> Result<Option<i64>, StoreFault>;
    /// Marks a row sent.
    ///
    /// # Errors
    /// Fails when the mark cannot be written. The row stays queued.
    fn mark_sent(&self, id: i64) -> Result<(), StoreFault>;
    /// Records a failed attempt and the next try time.
    ///
    /// # Errors
    /// Fails when the attempt cannot be written.
    fn retry_later(&self, id: i64, attempts: u32, next_try_ms: i64) -> Result<(), StoreFault>;
    /// Drops one row.
    ///
    /// # Errors
    /// Fails when the row cannot be removed.
    fn drop_row(&self, id: i64) -> Result<(), StoreFault>;
    /// Drops the rows of one message of a task.
    ///
    /// # Errors
    /// Fails when the rows cannot be removed.
    fn drop_group(&self, task_id: &str, group_id: i64) -> Result<(), StoreFault>;
    /// Records the calls of a farewell row that are done.
    ///
    /// # Errors
    /// Fails when the step cannot be written.
    fn set_step(&self, id: i64, step: u32) -> Result<(), StoreFault>;
    /// The card of a direct row, when it has one.
    ///
    /// # Errors
    /// Fails when the store cannot be read.
    fn card_of(&self, row_id: i64) -> Result<Option<CardSend>, StoreFault>;
    /// Stores the message that shows a sent card.
    ///
    /// # Errors
    /// Fails when the message cannot be written.
    fn card_sent(&self, card_id: i64, message: &MessageRef) -> Result<(), StoreFault>;
}

/// The surfaces of one channel.
pub trait SurfaceStore {
    /// The surface row of a task.
    ///
    /// # Errors
    /// Fails when the store cannot be read.
    fn surface(&self, task_id: &str) -> Result<Option<SurfaceRow>, StoreFault>;
    /// Writes the surface row of a task.
    ///
    /// # Errors
    /// Fails when the row cannot be written.
    fn save_surface(&self, task_id: &str, row: &SurfaceRow) -> Result<(), StoreFault>;
    /// Stores the title the channel confirmed.
    ///
    /// # Errors
    /// Fails when the title cannot be written.
    fn set_title(&self, task_id: &str, title: &str) -> Result<(), StoreFault>;
    /// Stores the closed flag the channel confirmed.
    ///
    /// # Errors
    /// Fails when the flag cannot be written.
    fn set_closed(&self, task_id: &str, closed: bool) -> Result<(), StoreFault>;
    /// Sets the earliest time a gone surface may be replaced.
    ///
    /// # Errors
    /// Fails when the time cannot be written.
    fn set_recreate_ok_at(&self, task_id: &str, at_ms: i64) -> Result<(), StoreFault>;
    /// The raw title and phase of a task that has no surface yet. `None` when the task is gone.
    ///
    /// # Errors
    /// Fails when the store cannot be read.
    fn task_title(&self, task_id: &str) -> Result<Option<(String, Phase)>, StoreFault>;
}

/// The clock and the wake signal in one. The daemon runs its sweeps inside `rest`, after a quiet step.
pub trait Rest {
    /// The time now in Unix ms.
    fn now_ms(&self) -> i64;
    /// Waits at most `d`. Returns true when woken early.
    fn rest(&self, d: Duration) -> bool;
}
