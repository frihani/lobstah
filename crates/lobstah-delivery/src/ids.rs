//! Text ids. Each is built once, where text enters, and is valid after that.

use std::error::Error;
use std::fmt;

/// The most bytes in an area, thread, message, user or channel id.
pub const MAX_ID_BYTES: usize = 256;

/// The most bytes in an action id. It is the strictest limit of any channel.
pub const MAX_ACTION_ID_BYTES: usize = 64;

/// Why a text did not become an id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdError {
    /// The text is empty.
    Empty,
    /// The text is longer than the limit.
    TooLong,
    /// The text holds a control character.
    Control,
    /// A channel name may hold only lowercase letters, digits and `-`.
    BadName,
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "the id is empty",
            Self::TooLong => "the id is too long",
            Self::Control => "the id holds a control character",
            Self::BadName => "the channel name has a character outside a-z, 0-9 and -",
        })
    }
}

impl Error for IdError {}

fn check(text: &str, max: usize) -> Result<(), IdError> {
    if text.is_empty() {
        Err(IdError::Empty)
    } else if text.len() > max {
        Err(IdError::TooLong)
    } else if text.chars().any(char::is_control) {
        Err(IdError::Control)
    } else {
        Ok(())
    }
}

macro_rules! text_id {
    ($(#[$doc:meta])* $name:ident, $max:expr) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            /// Checks `text` and keeps it.
            ///
            /// # Errors
            /// Returns `IdError` when the text is empty, too long or holds a control character.
            pub fn parse(text: &str) -> Result<Self, IdError> {
                check(text, $max)?;
                Ok(Self(text.to_owned()))
            }

            /// The id as text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

text_id!(
    /// The place where tasks talk: a group chat or a channel.
    AreaId,
    MAX_ID_BYTES
);
text_id!(
    /// One thread inside an area: a topic or a parent message.
    ThreadId,
    MAX_ID_BYTES
);
text_id!(
    /// One message inside a surface.
    MessageId,
    MAX_ID_BYTES
);
text_id!(
    /// Who sent an inbound event. The caller compares it with the one allowed id.
    UserRef,
    MAX_ID_BYTES
);
text_id!(
    /// An opaque button id, at most `MAX_ACTION_ID_BYTES` bytes.
    ActionId,
    MAX_ACTION_ID_BYTES
);

/// A channel name such as `chat-a`. It is stored in the `channel` column.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChannelName(String);

impl ChannelName {
    /// Checks `text` and keeps it. Only lowercase letters, digits and `-` pass.
    ///
    /// # Errors
    /// Returns `IdError` when the text is empty, too long or has another character.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        check(text, 32)?;
        if text.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            Ok(Self(text.to_owned()))
        } else {
            Err(IdError::BadName)
        }
    }

    /// The name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ChannelName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
