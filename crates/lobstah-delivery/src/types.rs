//! The neutral value types that cross the contract.

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::{ActionId, UserRef};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};

/// How fast a call must finish. A quick call uses a short deadline, so a slow reply cannot hold the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Urgency {
    /// The usual deadline.
    Normal,
    /// A short deadline.
    Quick,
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

/// What `Channel::set_icon` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconSet {
    /// The icon is set on the surface.
    Set,
    /// The channel has no such icon now. Nothing changed. The caller does not count it as a call.
    Missing,
}

/// One command in a published menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    /// The command name, without a prefix.
    pub name: &'static str,
    /// A short help line.
    pub help: &'static str,
}

/// One button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    /// The text on the button.
    pub label: Outgoing,
    /// The id sent back when the user taps it.
    pub action: ActionId,
}

/// The buttons of a message. A card holds no text: the text is `Outbound::text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    /// The buttons, one inner list per row.
    pub rows: Vec<Vec<Button>>,
}

/// One message to send. Only redacted text can be in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outbound {
    /// The message text. It is the only text that goes out. A card adds buttons and no text.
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
    /// A tap whose button id the flows cannot read. The flows only answer it, with the token.
    BadTap {
        /// The message that holds the button.
        on: MessageRef,
        /// The platform token for `Channel::answer_tap`.
        token: String,
    },
    /// An edit of an earlier message. The flows ignore it.
    Edited,
    /// Content the flows cannot use. They send the fixed reply for it.
    Unsupported,
    /// An item with nothing to act on, such as a service message. The allowlist still sees it.
    Ignored,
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
    /// The sender. `None` when the event names none.
    pub from: Option<UserRef>,
    /// The sender is a bot.
    pub bot: bool,
    /// The surface of the event. `None` means top level.
    pub surface: Option<SurfaceRef>,
    /// What the event carries.
    pub kind: InKind,
    /// The cursor to save before this event is handled. `None` means the batch cursor covers it.
    /// A crash then never replays an event that was handled, and never skips one that was not.
    pub after: Option<String>,
}

/// Why an item is in the batch but is not an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipWhy {
    /// An item that has no usable id. The caller waits one backoff step.
    Malformed,
    /// One item is over the size cap, and a poll for one item alone failed too.
    /// A `next_cursor` in the batch means the cursor moves past it. No `next_cursor` means it cannot move.
    TooLarge,
}

impl SkipWhy {
    /// A fixed short reason for a log line.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Malformed => "no usable id",
            Self::TooLarge => "over the size cap",
        }
    }
}

/// One item that never becomes an event. It never reaches a flow. The caller logs the ids and the reason only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skipped {
    /// The dedup key, or empty when the item has none.
    pub key: String,
    /// The sender, when the item names one.
    pub from: Option<UserRef>,
    /// Why it is not an event.
    pub why: SkipWhy,
}

/// The result of one poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    /// The events, oldest first.
    pub events: Vec<InEvent>,
    /// The items left out, with the reason.
    pub skipped: Vec<Skipped>,
    /// The cursor to save and pass to the next poll.
    pub next_cursor: Option<String>,
}
