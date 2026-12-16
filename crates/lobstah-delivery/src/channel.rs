//! The outbound side of a channel.

use lobstah_core::channel::{Outgoing, Title};

use crate::error::DeliveryError;
use crate::limits::Limits;
use crate::types::{CommandSpec, FileRef, IconSet, Outbound, Urgency};
use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};

/// Outbound and file calls. An adapter implements it. It never touches the database.
pub trait Channel: Send + Sync {
    /// The name of this channel.
    fn name(&self) -> ChannelName;

    /// What this channel can take and do.
    fn limits(&self) -> &Limits;

    /// Creates the task surface and returns its ref.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn open_surface(&self, title: &Title, icon: Icon) -> Result<SurfaceRef, DeliveryError>;

    /// Posts one message. The text is already within `limits().max_text`.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn send(&self, to: &SurfaceRef, msg: &Outbound) -> Result<MessageRef, DeliveryError>;

    /// Replaces the text or card of one of our own messages. Used only when `limits().edit` is true.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn edit(&self, at: &MessageRef, msg: &Outbound) -> Result<(), DeliveryError>;

    /// Removes the buttons from one of our own messages and keeps its text.
    /// `Urgency::Quick` uses a short deadline.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn clear_buttons(&self, at: &MessageRef, urgency: Urgency) -> Result<(), DeliveryError>;

    /// Retitles the surface and shows the state. Use `retitle` to change the title alone.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn set_state(&self, surface: &SurfaceRef, title: &Title, icon: Icon) -> Result<(), DeliveryError>;

    /// Changes the title of the surface and nothing else. `DeliveryError::Unchanged` means the title was in place.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn retitle(&self, surface: &SurfaceRef, title: &Title) -> Result<(), DeliveryError>;

    /// Marks the surface finished. It never deletes it and does not change the title.
    /// `DeliveryError::Unchanged` means the surface was closed.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn close(&self, surface: &SurfaceRef) -> Result<(), DeliveryError>;

    /// Removes the surface for good. The default refuses, and the caller then closes it instead.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails. `DeliveryError::Gone` means it was already removed.
    fn delete(&self, _surface: &SurfaceRef) -> Result<(), DeliveryError> {
        Err(DeliveryError::Rejected("this channel does not delete a surface".to_owned()))
    }

    /// Marks a finished surface live again. It does not change the title.
    /// `DeliveryError::Unchanged` means the surface was open.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn reopen(&self, surface: &SurfaceRef) -> Result<(), DeliveryError>;

    /// Sets the state icon of the surface. The title is not touched. `IconSet::Missing` means the channel has no such icon now.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails. The default refuses: the channel has no state icon.
    fn set_icon(&self, _surface: &SurfaceRef, _icon: Icon) -> Result<IconSet, DeliveryError> {
        Err(DeliveryError::Rejected("this channel has no state icon".to_owned()))
    }

    /// Shows a working signal. Used only when `limits().typing` is true.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn typing(&self, surface: &SurfaceRef) -> Result<(), DeliveryError>;

    /// Publishes the command menu. Used only when `limits().command_menu` is true.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn sync_commands(&self, commands: &[CommandSpec]) -> Result<(), DeliveryError>;

    /// Tells the platform that a tap arrived.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn answer_tap(&self, token: &str, note: &Outgoing) -> Result<(), DeliveryError>;

    /// Downloads a file the user sent. It refuses a file above `max_bytes`.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails or the file is too large.
    fn fetch_file(&self, file: &FileRef, max_bytes: u64) -> Result<Vec<u8>, DeliveryError>;

    /// Who the channel account is, for setup and checks: a handle or a display name.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn identity(&self) -> Result<String, DeliveryError>;

    /// Sends a file with a caption. The name is redacted text. `ext` is the extension of the original name,
    /// without a dot. It alone gives the content type, so a redacted name does not change it.
    ///
    /// # Errors
    /// Returns `DeliveryError` when the platform call fails.
    fn send_file(
        &self,
        to: &SurfaceRef,
        name: &Outgoing,
        ext: &str,
        bytes: &[u8],
        caption: &Outgoing,
    ) -> Result<MessageRef, DeliveryError>;
}
