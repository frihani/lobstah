//! The tool side of the poll loop: the cursor in the database and the configured ids of the allowlist.
//!
//! The allowlist decision and the routing are neutral, in `lobstah_chat::inbound`. The ids come from the config only.

use lobstah_chat::inbound::{Allow, CursorFault, CursorStore};
use lobstah_database::SqliteStore;
use lobstah_tasks::ChannelState;
use lobstah_telegram::ids;

/// The configured ids. A zero accepts nothing.
#[derive(Clone, Copy, Debug)]
pub struct Allowed {
    pub user_id: i64,
    pub chat_id: i64,
}

impl Allowed {
    /// The neutral allowlist of these ids. A zero id is not set.
    pub fn allow(self) -> Allow {
        let set = |n: i64| (n != 0).then_some(n);
        Allow {
            user: set(self.user_id).map(lobstah_core::channel::ids::UserRef::from_number),
            area: ids::area_opt(self.chat_id),
        }
    }
}

/// The cursor of the Telegram channel, in the database.
pub struct DbCursor(pub SqliteStore);

impl CursorStore for DbCursor {
    fn load(&self) -> Result<Option<String>, CursorFault> {
        let saved = self.0.cursor(&ids::CHANNEL).map_err(|_| CursorFault)?;
        // Text that is not a number is an error, never "none saved".
        match saved {
            Some(text) if ids::offset(&text).is_none() => Err(CursorFault),
            other => Ok(other),
        }
    }

    fn save(&self, next: &str) -> Result<(), CursorFault> {
        self.0.set_cursor(&ids::CHANNEL, next).map_err(|_| CursorFault)
    }
}
