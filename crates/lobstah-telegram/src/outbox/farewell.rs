//! The farewell of a deleted task (SPEC 31.1 step 2, SPEC 28): tell the topic, relabel it, close it.
//! The row holds the chat and the thread, so the delete of the task does not remove it. A gone topic ends it quietly.
//! Nothing here creates a topic or deletes one.

use lobstah_core::channel::{Outgoing, Title};
use lobstah_core::telegram::Class;

use super::topic::{gone_again, settled};
use super::{FAREWELL_TEXT, Fail, OutboxRow, SendLoop};
use crate::client::BotTransport;

impl<T: BotTransport> SendLoop<'_, T> {
    /// Runs the calls of the row that are not done. `step` counts them: 0 message, 1 relabel, 2 close.
    pub(super) fn farewell(&self, row: &OutboxRow) -> Result<(), Fail> {
        let (chat, thread) = (row.chat_id, row.thread_id);
        if row.step == 0 {
            let said = self.client.send_message(chat, thread, &Outgoing::new(FAREWELL_TEXT), true);
            match said {
                // The message is a courtesy: a topic that refuses it is still relabeled and closed.
                Err(e) if e.class() == Class::Drop => (self.log)(&format!("telegram: farewell {} not said", row.id)),
                other => {
                    other.map(|_| ()).map_err(gone_again)?;
                }
            }
            self.progress(row, 1);
        }
        if row.step <= 1 {
            settled(self.client.edit_forum_topic(chat, thread, &Title::deleted(&row.text))).map_err(gone_again)?;
            self.progress(row, 2);
        }
        settled(self.client.close_forum_topic(chat, thread)).map_err(gone_again)
    }

    fn progress(&self, row: &OutboxRow, step: u32) {
        if self.outbox.set_step(row.id, step).is_err() {
            (self.log)(&format!("telegram: the step of farewell {} was not saved, a call may repeat", row.id));
        }
    }
}
