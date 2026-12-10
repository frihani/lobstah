//! The outbox part of the channel store port.

use crate::channel_store::rows::{Enqueued, NewRows, OutboxRow, RowCard, Target};
use crate::errors::AppError;
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::ChannelName;

/// Storage for the channel outbox. Every call is one statement or one transaction.
pub trait ChannelOutbox: Send + Sync {
    /// Queues one row per chunk, in order, under one transaction. The chunks share a group id.
    /// A second enqueue with the same key in the channel queues nothing. Over the cap the oldest rows go.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`], also when the task does not exist.
    fn outbox_enqueue(
        &self,
        channel: &ChannelName,
        task_id: &str,
        rows: &NewRows<'_>,
        now_ms: i64,
    ) -> Result<Enqueued, AppError>;

    /// Queues one reply for a place with no task, so a delete removes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_enqueue_direct(&self, to: &Target, text: &Outgoing, now_ms: i64) -> Result<(), AppError>;

    /// Queues one reply for a place with a keyboard and its card. The keyboard is compact JSON of redacted labels.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_enqueue_card(
        &self,
        to: &Target,
        text: &Outgoing,
        keyboard: &str,
        card_id: i64,
        now_ms: i64,
    ) -> Result<(), AppError>;

    /// Queues the farewell of a deleted task: one row at the task's surface, with no task. A task with no surface
    /// queues nothing. A surface gets one farewell. Returns whether a row was queued.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_queue_farewell(
        &self,
        channel: &ChannelName,
        task_id: &str,
        title: &Outgoing,
        now_ms: i64,
    ) -> Result<bool, AppError>;

    /// The oldest queued row of each task whose next try is due, in id order.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_heads_due(&self, channel: &ChannelName, now_ms: i64) -> Result<Vec<OutboxRow>, AppError>;

    /// The earliest next try among the oldest queued rows, or `None` when nothing is queued.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_next_due(&self, channel: &ChannelName) -> Result<Option<i64>, AppError>;

    /// Marks a row sent. The newest sent rows of the channel stay for the event key check.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_mark_sent(&self, channel: &ChannelName, id: i64) -> Result<(), AppError>;

    /// Records a failed attempt and the next try time.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_retry(&self, channel: &ChannelName, id: i64, attempts: u32, next_try_ms: i64) -> Result<(), AppError>;

    /// Records the calls of a farewell row that are done.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn set_outbox_step(&self, channel: &ChannelName, id: i64, step: u32) -> Result<(), AppError>;

    /// Drops one queued row.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_drop(&self, channel: &ChannelName, id: i64) -> Result<(), AppError>;

    /// Drops the queued rows of one message: the rows of the task with that group id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_drop_group(&self, channel: &ChannelName, task_id: &str, group_id: i64) -> Result<usize, AppError>;

    /// The number of queued rows of a task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_queued(&self, channel: &ChannelName, task_id: &str) -> Result<usize, AppError>;

    /// The keyboard and card of an outbox row, when it has them.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_row_card(&self, channel: &ChannelName, row_id: i64) -> Result<Option<RowCard>, AppError>;

    /// True when a top-level message row that starts with `prefix` was queued at or after `since_ms`, in any state.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn outbox_row_since(&self, channel: &ChannelName, prefix: &str, since_ms: i64) -> Result<bool, AppError>;
}
