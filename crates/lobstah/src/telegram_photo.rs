//! What `task.send_photo` needs from the Telegram side: the client and the store.
//! The Telegram thread sets it once at start. The photo path has no outbox and no retry.

use std::sync::Arc;

use lobstah_database::SqliteStore;
use lobstah_telegram::{BotClient, UreqTransport};

pub(crate) struct PhotoWire {
    pub client: BotClient<Arc<UreqTransport>>,
    pub store: Arc<SqliteStore>,
}
