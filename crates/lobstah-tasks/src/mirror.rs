//! The two triggers of the Telegram mirror: a completed reply and a failed turn.
//! Both run under the task guard. They only call the `Notifier`, which writes rows and never waits.

use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use crate::turns::{TURN_TEXT_MAX, TurnState};
use lobstah_core::derive;
use lobstah_core::state::Turn;
use lobstah_core::telegram::{error_key, loose_reply_key, reply_key};

impl Tasks {
    /// Hands a completed reply of a `Stop` to the notifier. Call it before the turn record closes.
    ///
    /// The key holds the task id and the id of the turn the reply closes. A repeated `Stop` finds that turn
    /// completed with the same reply and gets the same key. With no such turn the key holds the task id, the last
    /// turn id and a hash of the reply.
    pub(crate) fn mirror_reply(&self, task: &TaskRecord, reply: &str) {
        let turns = self.store.turns(&task.id).unwrap_or_default();
        let key = match turns.last() {
            Some(t) if t.state == TurnState::InProgress => reply_key(task.id.as_str(), t.id),
            Some(t) if t.state == TurnState::Completed && t.reply == derive::bounded(reply, TURN_TEXT_MAX) => {
                reply_key(task.id.as_str(), t.id)
            }
            other => loose_reply_key(task.id.as_str(), other.map_or(0, |t| t.id), reply),
        };
        self.notifier.reply_completed(&task.id, reply, &key);
    }

    /// A `StopFailure` of the task's own session ends a working turn in ERROR and queues one alert.
    /// A repeat finds the turn already in ERROR and does nothing.
    pub(crate) fn fail_turn(&self, task: &TaskRecord) -> Result<(), crate::errors::AppError> {
        if task.turn != Turn::Working {
            return Ok(());
        }
        let now = self.clock.now();
        let turns = self.store.turns(&task.id).unwrap_or_default();
        let open = turns.iter().rev().find(|t| t.state == TurnState::InProgress).or(turns.last());
        let key = error_key(task.id.as_str(), open.map_or(0, |t| t.id));
        self.close_turn_record(task, None, &now);
        self.store.set_states(&task.id, task.runtime, Turn::Error, &now)?;
        self.notifier.turn_failed(&task.id, &key);
        Ok(())
    }
}
