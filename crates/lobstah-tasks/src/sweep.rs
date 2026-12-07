//! The topic sweep use case (SPEC 28). Only `lobstah maintain` calls it, through the daemon. No timer calls it.

use crate::tasks::Tasks;
use lobstah_core::search;

impl Tasks {
    /// Asks the notifier to close the topics of tasks finished for longer than the window.
    /// Returns how many closes it queued. Telegram confirms each close later, and only then is the closed flag written.
    #[must_use]
    pub fn sweep_topics(&self) -> usize {
        search::epoch_secs(&self.clock.now()).map_or(0, |now| self.notifier.sweep_finished_topics(now))
    }
}
