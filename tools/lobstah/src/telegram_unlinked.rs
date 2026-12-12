//! Threads no task owns (owner decisions 30 and 31). The text rules are neutral, in `lobstah_chat::inbound`.
//! The commands still ask this one: a General command in a thread with no task runs and answers in that thread.

use lobstah_tasks::ChannelSurfaces;
use lobstah_telegram::ids;

use crate::telegram_handler::Handler;

impl Handler {
    /// `Some(true)` when no task owns `thread`, `Some(false)` for General or a task topic, `None` when the lookup failed.
    pub(crate) fn unlinked(&self, thread: Option<i64>) -> Option<bool> {
        let Some(thread) = thread else { return Some(false) };
        match self.store.task_of_thread(&ids::surface(self.chat_id, thread)) {
            Ok(found) => Some(found.is_none()),
            Err(_) => {
                (self.log)("telegram: the topic lookup failed");
                None
            }
        }
    }
}
