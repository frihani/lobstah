//! Checked identifiers. Each one is built once, where text enters, and is valid after that.
//!
//! The fields are private, so code outside this module cannot make a value without the check.
//! UUID text is lowercase hex in the 8-4-4-4-12 shape. Upper case is refused, because the
//! program writes only lowercase and one spelling keeps equal ids equal as text.
//!
//! A value of one id type cannot stand in for another:
//!
//! ```compile_fail,E0308
//! use lobstah_core::ids::{RuntimeId, TaskId};
//! fn wants_task(_: &TaskId) {}
//! wants_task(&RuntimeId::from_bytes([0; 16]));
//! ```
//!
//! The same call with the right type compiles:
//!
//! ```
//! use lobstah_core::ids::TaskId;
//! fn wants_task(_: &TaskId) {}
//! wants_task(&TaskId::from_bytes([0; 16]));
//! ```

use alloc::string::String;
use core::fmt;

/// Why a text is not a valid identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdError {
    /// The text is not lowercase UUID text.
    Uuid,
    /// The text is not six lowercase hex characters.
    ShortId,
    /// The text is empty or has a character other than an ASCII letter, digit or `-`.
    SessionName,
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Uuid => "not a lowercase UUID",
            Self::ShortId => "not six lowercase hex characters",
            Self::SessionName => "not a session name of ASCII letters, digits and `-`",
        })
    }
}

impl core::error::Error for IdError {}

fn is_lower_hex(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, 'a'..='f')
}

fn is_uuid(text: &str) -> bool {
    text.chars().count() == 36
        && text.chars().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { is_lower_hex(c) })
}

fn format_uuid(bytes: [u8; 16]) -> String {
    let nibble = |n: u8| char::from_digit(u32::from(n), 16).unwrap_or('0');
    bytes
        .iter()
        .enumerate()
        .flat_map(|(i, b)| {
            matches!(i, 4 | 6 | 8 | 10).then_some('-').into_iter().chain([nibble(b >> 4), nibble(b & 15)])
        })
        .collect()
}

macro_rules! uuid_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub struct $name {
            value: String,
        }

        impl $name {
            /// Checks that `text` is lowercase UUID text.
            ///
            /// # Errors
            ///
            /// Fails with [`IdError::Uuid`] for any other text.
            pub fn parse(text: &str) -> Result<Self, IdError> {
                if is_uuid(text) { Ok(Self { value: String::from(text) }) } else { Err(IdError::Uuid) }
            }

            /// Builds the id from 16 random bytes. No check is needed, since the form is fixed.
            pub fn from_bytes(bytes: [u8; 16]) -> Self {
                Self { value: format_uuid(bytes) }
            }

            /// The id as text.
            pub fn as_str(&self) -> &str {
                &self.value
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.value)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = IdError;

            fn try_from(text: &str) -> Result<Self, IdError> {
                Self::parse(text)
            }
        }
    };
}

uuid_id!(
    /// The identity of a task.
    TaskId
);
uuid_id!(
    /// The id that a task's terminal session gets in its environment.
    RuntimeId
);
uuid_id!(
    /// The identity of a reminder.
    ReminderId
);
uuid_id!(
    /// The identity of a prediction.
    BetId
);
uuid_id!(
    /// The id of a Claude session, as Claude reports it in a hook event.
    ClaudeSessionId
);

impl TaskId {
    /// The first six characters of the id with dashes removed.
    pub fn short_id(&self) -> ShortId {
        ShortId { value: self.value.chars().filter(|c| *c != '-').take(6).collect() }
    }
}

/// The six lowercase hex characters that name a task in lists and in session names.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ShortId {
    value: String,
}

impl ShortId {
    /// Checks that `text` is six lowercase hex characters.
    ///
    /// # Errors
    ///
    /// Fails with [`IdError::ShortId`] for any other text.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        if text.chars().count() == 6 && text.chars().all(is_lower_hex) {
            Ok(Self { value: String::from(text) })
        } else {
            Err(IdError::ShortId)
        }
    }

    /// The short id as text.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for ShortId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value)
    }
}

impl TryFrom<&str> for ShortId {
    type Error = IdError;

    fn try_from(text: &str) -> Result<Self, IdError> {
        Self::parse(text)
    }
}

/// A tmux session name of ASCII letters, digits and `-`, which tmux does not treat as special.
///
/// Only [`SessionName::parse`] makes one, so a tmux call can take only a checked name:
///
/// ```compile_fail,E0451
/// use lobstah_core::ids::SessionName;
/// let _ = SessionName { value: String::from("a#b") };
/// ```
///
/// The constructor accepts a good name and refuses a bad one:
///
/// ```
/// use lobstah_core::ids::SessionName;
/// assert!(SessionName::parse("lb-abc123-x").is_ok());
/// assert!(SessionName::parse("a#b").is_err());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionName {
    value: String,
}

impl SessionName {
    /// Checks that `text` is a valid session name.
    ///
    /// # Errors
    ///
    /// Fails with [`IdError::SessionName`] for an empty text or a character that is not allowed.
    pub fn parse(text: &str) -> Result<Self, IdError> {
        if !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            Ok(Self { value: String::from(text) })
        } else {
            Err(IdError::SessionName)
        }
    }

    /// The name as text.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

impl fmt::Display for SessionName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value)
    }
}

impl TryFrom<&str> for SessionName {
    type Error = IdError;

    fn try_from(text: &str) -> Result<Self, IdError> {
        Self::parse(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::{String, ToString};

    const GOOD: &str = "00000100-0000-4000-8000-000000000000";

    #[test]
    fn uuid_text_is_checked() {
        assert_eq!(TaskId::parse(GOOD).map(|t| t.to_string()), Ok(String::from(GOOD)));
        for bad in [
            "",
            "x",
            "0A1B2C3D-1111-4222-8333-444455556666",
            "0000010000-0000-4000-8000-000000000000",
            "0000010g-0000-4000-8000-000000000000",
        ] {
            assert_eq!(RuntimeId::parse(bad), Err(IdError::Uuid), "{bad}");
        }
    }

    #[test]
    fn bytes_make_the_canonical_form() {
        let id = ClaudeSessionId::from_bytes([0, 0, 1, 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(id.as_str(), GOOD);
        assert_eq!(ClaudeSessionId::parse(id.as_str()), Ok(id));
    }

    #[test]
    fn the_short_id_is_the_first_six_hex_characters() {
        let short = TaskId::from_bytes([0xab, 0xcd, 0xef, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]).short_id();
        assert_eq!(short.as_str(), "abcdef");
        assert_eq!(ShortId::try_from("abcdef"), Ok(short));
        for bad in ["", "abcde", "abcdefg", "ABCDEF", "abc-ef"] {
            assert_eq!(ShortId::parse(bad), Err(IdError::ShortId), "{bad}");
        }
    }

    #[test]
    fn session_names_refuse_special_characters() {
        assert!(SessionName::parse("lb-abc123-x").is_ok());
        for bad in ["a#b", "a.b", "a:b", "#(x)", "", "a b"] {
            assert_eq!(SessionName::parse(bad), Err(IdError::SessionName), "{bad}");
        }
    }
}
