//! The surface part of the channel store port.

use crate::channel_store::rows::{IconDue, SurfaceRow};
use crate::errors::AppError;
use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::surface::SurfaceRef;

/// Storage for surfaces and their icons. Every call is one statement or one transaction.
pub trait ChannelSurfaces: Send + Sync {
    /// The surface row of a task in a channel.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn surface(&self, channel: &ChannelName, task_id: &str) -> Result<Option<SurfaceRow>, AppError>;

    /// The place of the task's open surface, when it has one.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn surface_thread(&self, channel: &ChannelName, task_id: &str) -> Result<Option<SurfaceRef>, AppError>;

    /// The task whose surface is at this place.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn task_of_thread(&self, at: &SurfaceRef) -> Result<Option<String>, AppError>;

    /// Writes the surface row of a task, replacing an older one of the same channel.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn save_surface(&self, task_id: &str, row: &SurfaceRow, now_ms: i64) -> Result<(), AppError>;

    /// Binds a task to an existing place with an empty title. A place that has a task, or a task that has a surface
    /// in the channel, gets no row. Returns whether a row was written.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn adopt_surface(&self, task_id: &str, at: &SurfaceRef, now_ms: i64) -> Result<bool, AppError>;

    /// Removes the surface row of a task in a channel. It does not touch the channel.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn forget_surface(&self, channel: &ChannelName, task_id: &str) -> Result<(), AppError>;

    /// Stores the title the channel confirmed.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn set_surface_title(&self, channel: &ChannelName, task_id: &str, title: &str, now_ms: i64)
    -> Result<(), AppError>;

    /// Stores the closed flag the channel confirmed.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn set_surface_closed(
        &self,
        channel: &ChannelName,
        task_id: &str,
        closed: bool,
        now_ms: i64,
    ) -> Result<(), AppError>;

    /// Sets the earliest time a gone surface of the task may be replaced.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn set_surface_recreate_ok_at(
        &self,
        channel: &ChannelName,
        task_id: &str,
        at_ms: i64,
        now_ms: i64,
    ) -> Result<(), AppError>;

    /// The title and lifecycle name of a task, for a surface that has no row yet.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn task_title(&self, task_id: &str) -> Result<Option<(String, String)>, AppError>;

    /// The places of the open surfaces whose task shows the typing indicator, at most `limit`, by task id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn surfaces_working(&self, channel: &ChannelName, limit: usize) -> Result<Vec<SurfaceRef>, AppError>;

    /// The open surfaces whose stored icon differs from the icon their task wants, by task id, at most `limit`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn icons_due(&self, channel: &ChannelName, limit: usize) -> Result<Vec<IconDue>, AppError>;

    /// Records the icon last set on the surface of a task. A task without a surface changes nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn set_icon(&self, channel: &ChannelName, task_id: &str, icon: Icon) -> Result<(), AppError>;
}
