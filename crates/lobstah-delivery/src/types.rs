//! The neutral value types that cross the contract.

use lobstah_core::telegram::Outgoing;

use crate::ids::{ActionId, AreaId, ChannelName, MessageId, ThreadId, UserRef};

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

/// The state a surface shows next to its title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateIcon {
    /// Nothing runs.
    Idle,
    /// Claude works.
    Working,
    /// Claude waits for the user.
    Waiting,
    /// The task is done.
    Done,
    /// The task is archived.
    Archived,
    /// The task failed.
    Failed,
}

/// A file the user sent, before it is fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRef {
    /// The platform file id.
    pub id: String,
    /// The file name.
    pub name: String,
    /// The size in bytes.
    pub size: u64,
}

/// One command in a published menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    /// The command name, without a prefix.
    pub name: String,
    /// A short help line.
    pub help: String,
}

/// One button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    /// The text on the button.
    pub label: Outgoing,
    /// The id sent back when the user taps it.
    pub action: ActionId,
}

/// A message with buttons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    /// The first line of the card.
    pub title: Outgoing,
    /// The text under the title.
    pub body: Outgoing,
    /// The buttons, one inner list per row.
    pub rows: Vec<Vec<Button>>,
}

/// One message to send. Only redacted text can be in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outbound {
    /// The message text.
    pub text: Outgoing,
    /// The buttons, if any.
    pub card: Option<Card>,
    /// The message should notify the user.
    pub alert: bool,
}

/// What an inbound event carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InKind {
    /// Plain text.
    Text {
        /// The text.
        text: String,
    },
    /// A command with its arguments.
    Command {
        /// The command name, without a prefix.
        name: String,
        /// The text after the name.
        args: String,
    },
    /// A tap on a button.
    Tap {
        /// The id of the tapped button.
        action: ActionId,
        /// The message that holds the button.
        on: MessageRef,
        /// The platform token for `Channel::answer_tap`.
        token: String,
    },
    /// Content the flows cannot use. They send the fixed reply for it.
    Unsupported,
    /// A file.
    Attachment {
        /// The file to fetch.
        file: FileRef,
        /// The text sent with the file.
        caption: String,
    },
}

/// One inbound event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InEvent {
    /// The dedup key, built by the adapter.
    pub key: String,
    /// The sender.
    pub from: UserRef,
    /// The surface of the event. `None` means top level.
    pub surface: Option<SurfaceRef>,
    /// What the event carries.
    pub kind: InKind,
}

/// The result of one poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    /// The events, oldest first.
    pub events: Vec<InEvent>,
    /// The cursor to save and pass to the next poll.
    pub next_cursor: Option<String>,
}
