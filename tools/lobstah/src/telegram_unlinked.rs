//! Threads no task owns, and slash text Lobstah does not own (owner decisions 30 and 31).
//!
//! A text in a thread with no task makes a task that takes over the thread. A General command there runs and
//! answers in that thread. In a task topic, slash text Lobstah does not own goes to Claude as typed.

use lobstah_core::channel::passes_to_claude;
use lobstah_tasks::ChannelSurfaces;
use lobstah_telegram::ids;

use crate::telegram_command::UNKNOWN;
use crate::telegram_handler::{GENERAL, Handler, To};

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

    /// Slash text with no name Lobstah handles. A task topic sends it to Claude, except `/delete` and `/purge`.
    /// General and an unlinked thread get the fixed line and no task.
    pub(crate) fn unknown_slash(&self, thread: Option<i64>, text: &str) {
        let to = To::Thread(thread.unwrap_or(GENERAL));
        let Some(t) = thread else { return self.say(&to, UNKNOWN) };
        match self.store.task_of_thread(&ids::surface(self.chat_id, t)) {
            Ok(Some(id)) if passes_to_claude(text, self.username(text).as_deref()) => self.deliver(&id, text, &to),
            Ok(_) => self.say(&to, UNKNOWN),
            Err(_) => (self.log)("telegram: the topic lookup failed"),
        }
    }
}
