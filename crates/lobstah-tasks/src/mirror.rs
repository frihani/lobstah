//! The two triggers of the Telegram mirror: a completed reply and a failed turn.
//! Both run under the task guard. They only call the `Notifier`, which writes rows and never waits.

use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use crate::turns::{TURN_TEXT_MAX, TurnState};
use lobstah_core::channel::display::{already_shown, text_mark};
use lobstah_core::channel::{error_key, loose_reply_key, reply_key};
use lobstah_core::derive;
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, TaskId};
use lobstah_core::state::Turn;
use lobstah_core::task::Lifecycle;

impl Tasks {
    /// Hands one displayed assistant message to the notifier, so the topic gets it as the turn runs.
    ///
    /// Only the task's own session counts, and only while the task is open. Blank text is skipped.
    /// The mark of the text is kept, so the `Stop` that follows does not send the same text again.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when no task matches, or with the store error.
    pub fn message_displayed(
        &self,
        ids: (Option<&TaskId>, Option<&RuntimeId>),
        session: Option<&ClaudeSessionId>,
        text: &str,
        key: &str,
    ) -> Result<(), crate::errors::AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let task = [
            all.iter().find(|t| ids.0.is_some_and(|id| t.id == *id)),
            all.iter().find(|t| ids.1.is_some_and(|id| t.runtime_id.as_ref() == Some(id))),
            all.iter().find(|t| session.is_some_and(|s| t.claude_session_id == *s)),
        ]
        .into_iter()
        .flatten()
        .next()
        .ok_or(crate::errors::AppError::NotFound)?;
        let own = session.is_some_and(|s| task.claude_session_id == *s);
        let sent_by_stop = self
            .replied
            .lock()
            .map_err(|_| crate::errors::AppError::Storage)?
            .get(task.id.as_str())
            .is_some_and(|m| *m == text_mark(text));
        if own && task.lifecycle == Lifecycle::Open && !text.trim().is_empty() && !sent_by_stop {
            self.shown
                .lock()
                .map_err(|_| crate::errors::AppError::Storage)?
                .insert(task.id.to_string(), text_mark(text));
            self.notifier.reply_completed(&task.id, text, key);
        }
        Ok(())
    }

    /// Takes the displayed mark of the task and says whether `Stop` text equals it.
    pub(crate) fn take_shown(&self, id: &TaskId, final_text: &str) -> bool {
        // no-mut: remove needs &mut
        let mark = self.shown.lock().ok().and_then(|mut m| m.remove(id.as_str()));
        already_shown(mark, final_text)
    }

    /// Forgets the displayed mark of the task: a new turn starts.
    pub(crate) fn clear_shown(&self, id: &TaskId) {
        // no-mut: remove needs &mut
        if let Ok(mut m) = self.shown.lock() {
            m.remove(id.as_str());
        }
        // no-mut: remove needs &mut
        if let Ok(mut m) = self.replied.lock() {
            m.remove(id.as_str());
        }
    }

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
        // no-mut: insert needs &mut
        if let Ok(mut m) = self.replied.lock() {
            m.insert(task.id.to_string(), text_mark(reply));
        }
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
