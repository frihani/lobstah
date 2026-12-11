//! The limits and abilities of one channel.

use lobstah_core::channel::utf16_len;

use lobstah_core::channel::ids::ActionId;

/// What one channel can take and do. The adapter fills it. The flows read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most UTF-16 code units in one message.
    pub max_text: usize,
    /// The most UTF-16 code units in one surface title.
    pub max_title: usize,
    /// The most UTF-16 code units in one file caption.
    pub max_caption: usize,
    /// The most bytes in one file we send.
    pub max_file_bytes: u64,
    /// The most bytes in one action id.
    pub max_action_id: usize,
    /// The least time between two sends to one area, in milliseconds. Zero means no gap.
    pub min_send_gap_ms: u64,
    /// The channel can show a typing signal.
    pub typing: bool,
    /// The channel can show a task state as an icon.
    pub state_icon: bool,
    /// The channel can publish a command menu.
    pub command_menu: bool,
    /// The channel can edit a sent message.
    pub edit: bool,
    /// The channel can hand over a file the user sent.
    pub files_in: bool,
    /// The channel can send a file.
    pub files_out: bool,
}

impl Limits {
    /// True when `text` fits in one message.
    #[must_use]
    pub fn text_fits(&self, text: &str) -> bool {
        utf16_len(text) <= self.max_text
    }

    /// True when `action` fits the action id limit of this channel.
    #[must_use]
    pub fn action_fits(&self, action: &ActionId) -> bool {
        action.as_str().len() <= self.max_action_id
    }
}
