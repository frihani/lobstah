//! The interaction part of the channel store port: what Claude asks and waits on, and how it ends.
//!
//! Interaction ids come from one table, so an id is unique across channels. The calls keyed only by an id name no
//! channel. A sweep or a lookup that lists rows names its channel.

use crate::errors::AppError;
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::{AreaId, ChannelName, MessageId, ThreadId};

/// One interaction. It holds text ids only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InteractionRow {
    /// The interaction id.
    pub id: i64,
    /// The task that asks.
    pub task_id: String,
    /// The Claude session that asks.
    pub session_id: String,
    /// `permission`, `question` or `plan`.
    pub kind: String,
    /// `pending`, `resolved`, `cancelled`, `expired`, or `handover` in a taken row.
    pub state: String,
    /// The answer of a resolved row.
    pub answer: Option<String>,
    /// The area of the card. Absent for the top level.
    pub area: Option<AreaId>,
    /// The thread of the card. Absent for the top level.
    pub thread: Option<ThreadId>,
    /// The message that shows the card. Absent until the send is confirmed.
    pub message: Option<MessageId>,
    /// True when the buttons of the card were cleared. A cleared card is never taken again.
    pub cleared: bool,
    /// Unix ms when a pending row expires.
    pub expires_at: i64,
}

/// What to store for a new interaction.
#[derive(Clone, Copy, Debug)]
pub struct NewInteraction<'a> {
    /// The channel that shows the card.
    pub channel: &'a ChannelName,
    /// The task that asks.
    pub task_id: &'a str,
    /// The Claude session that asks.
    pub session_id: &'a str,
    /// The area of the card. Absent for the top level.
    pub area: Option<&'a AreaId>,
    /// The thread of the card. Absent for the top level.
    pub thread: Option<&'a ThreadId>,
    /// Unix ms now.
    pub now_ms: i64,
    /// Unix ms when the row expires.
    pub expires_at: i64,
}

/// Storage for interactions: open, note, read and resolve.
pub trait ChannelInteractions: Send + Sync {
    /// Makes a pending permission interaction and queues its card in one transaction. `keyboard_of` builds the compact
    /// keyboard JSON from the new id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_open_permission(
        &self,
        new: &NewInteraction<'_>,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError>;

    /// Records a permission request shown in the terminal: the row is `cancelled` at once and one plain message is
    /// queued, with no keyboard and no interaction link.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_note_permission(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError>;

    /// Makes a pending question interaction and queues its card. `payload` is the options JSON and stays local.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_open_question(
        &self,
        new: &NewInteraction<'_>,
        payload: &str,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError>;

    /// Records a question shown in the terminal, like `interaction_note_permission`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_note_question(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError>;

    /// Makes a pending plan interaction and queues its card.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_open_plan(
        &self,
        new: &NewInteraction<'_>,
        text: &Outgoing,
        keyboard_of: impl FnOnce(i64) -> String,
    ) -> Result<i64, AppError>;

    /// Records a plan shown in the terminal, like `interaction_note_permission`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_note_plan(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError>;

    /// The interaction of a channel, in any state.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction(&self, channel: &ChannelName, id: i64) -> Result<Option<InteractionRow>, AppError>;

    /// Resolves a pending interaction. One conditional update decides, and a pending row past its expiry becomes
    /// `expired`. Returns whether this call won.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_resolve(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError>;

    /// Resolves a pending plan with `allow` or `deny`. Any other answer is refused before a write.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_resolve_plan(&self, id: i64, answer: &str, by: &str, now_ms: i64) -> Result<bool, AppError>;

    /// The number of stored options of a question row. `None` for another kind, a missing row or no payload.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_option_count(&self, id: i64) -> Result<Option<i64>, AppError>;

    /// The chosen option index of a resolved question row.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_choice(&self, id: i64) -> Result<Option<i64>, AppError>;

    /// Resolves a pending question with the option at `index`. An index outside the options is refused before a write.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn interaction_resolve_choice(&self, id: i64, index: i64, by: &str, now_ms: i64) -> Result<bool, AppError>;
}
