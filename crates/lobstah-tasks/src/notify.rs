//! The `Notifier` port: how a use case tells the outside world that a task's topic should change.
//! A use case never waits on it. The adapter writes rows and wakes its own thread.

use std::sync::Arc;

use crate::errors::AppError;
use crate::tasks::Tasks;
use lobstah_core::channel::Phase;
use lobstah_core::ids::TaskId;
use lobstah_core::task::Lifecycle;

/// A permission interaction the notifier opened. The hook waits at most `wait_ms` for its outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    pub id: i64,
    pub wait_ms: u64,
}

/// Where an interaction stands, as the waiting hook sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pending,
    Allow,
    Deny,
    /// A question was answered with the option at this index, counted from zero.
    Choice(u32),
    /// Expired, cancelled, unknown or unreadable. The hook decides nothing and Claude asks in the terminal.
    NoDecision,
}

/// Receives topic changes. Every method returns at once and never fails the use case.
pub trait Notifier: Send + Sync {
    /// The topic of task `id` should show `title` in `phase`. A task with no topic gets one. Calls are idempotent.
    fn surface_changed(&self, id: &TaskId, title: &str, phase: Phase);

    /// A new task takes over the existing topic `thread`. The adapter binds it, then queues one title sync.
    /// The default ignores the thread and gives the task a topic of its own.
    fn surface_adopted(&self, id: &TaskId, _thread: i64, title: &str, phase: Phase) {
        self.surface_changed(id, title, phase);
    }

    /// The task was marked done. The adapter tells its topic. The default says nothing.
    fn task_done(&self, _id: &TaskId) {}

    /// The task is about to be deleted. Its topic, if it has one, gets a farewell that outlives the task (SPEC 31.1).
    /// The caller holds the task guard and has not yet removed the rows. Nothing creates a topic. A topic is deleted only where it cannot be closed.
    fn task_deleted(&self, _id: &TaskId, _title: &str) {}

    /// An input with source `telegram` reached Claude. The task's topic gets the receipt (SPEC 23.1).
    fn input_delivered(&self, _id: &TaskId) {}

    /// A delayed paste of an input with source `telegram` failed before any text reached Claude.
    /// `lost` is false when the row is queued again: the next `send` to the task or the next `Stop` tries it again.
    /// `lost` is true when the requeue write failed too: the input is gone.
    fn input_failed(&self, _id: &TaskId, _lost: bool) {}

    /// A completed assistant reply of the task. `key` is stable across a repeated hook, so the adapter queues it once.
    /// The caller holds the task guard. The adapter only writes rows.
    fn reply_completed(&self, _id: &TaskId, _text: &str, _key: &str) {}

    /// The turn of the task became ERROR. `key` is stable across a repeated hook. The topic gets one fixed alert.
    fn turn_failed(&self, _id: &TaskId, _key: &str) {}

    /// Claude asks permission for `tool`. `detail` is one command line or path and stays local until redacted.
    /// The adapter opens an interaction and queues its card, or returns `None` and nothing is sent.
    fn permission_requested(&self, _id: &TaskId, _session: &str, _tool: &str, _detail: &str) -> Option<Opened> {
        None
    }

    /// Claude asks one single choice question with `(label, description)` options. The adapter opens an interaction
    /// and queues its card, or returns `None` and nothing is sent.
    fn question_requested(
        &self,
        _id: &TaskId,
        _session: &str,
        _question: &str,
        _options: &[(String, String)],
    ) -> Option<Opened> {
        None
    }

    /// Claude asks a question and an attached terminal had input within the window. The adapter records it and tells
    /// the topic, with no buttons. The caller holds the task guard.
    fn question_at_terminal(&self, _id: &TaskId, _session: &str, _question: &str) {}

    /// Claude asks to approve a plan. `path` and `plan` stay local until redacted and cut. The adapter opens an
    /// interaction and queues its card, or returns `None` and nothing is sent.
    fn plan_requested(&self, _id: &TaskId, _session: &str, _path: &str, _plan: &str) -> Option<Opened> {
        None
    }

    /// Claude asks to approve a plan and an attached terminal had input within the window. The adapter records it and
    /// tells the topic, with no buttons and no plan. The caller holds the task guard.
    fn plan_at_terminal(&self, _id: &TaskId, _session: &str) {}

    /// The presence window in seconds. Zero means the notifier does not want presence, so no terminal is queried.
    fn presence_window_s(&self) -> i64 {
        0
    }

    /// Claude asks permission for `tool` and an attached terminal had input within the window, so Claude draws its
    /// own prompt there. The adapter records it and tells the topic, with no buttons. The caller holds the task guard.
    fn permission_at_terminal(&self, _id: &TaskId, _session: &str, _tool: &str, _detail: &str) {}

    /// The outcome of an interaction. The default decides nothing.
    fn interaction_outcome(&self, _id: i64) -> Outcome {
        Outcome::NoDecision
    }

    /// The task, session and creation time (ms) of a pending card. The default knows none.
    fn pending_card(&self, _id: i64) -> Option<(TaskId, String, i64)> {
        None
    }

    /// Hands a pending card over to the terminal. True only when this call won against a tap. The default does nothing.
    fn hand_over(&self, _id: i64, _now_ms: i64) -> bool {
        false
    }

    /// The turn of the task ended or the session went away. Its pending interactions are cancelled.
    fn turn_ended(&self, _id: &TaskId) {}

    /// A due reminder cannot run. `text` is the finished nudge (SPEC 68.8). The adapter queues it to the task's topic,
    /// then sets `stuck_notified_at` of reminder `reminder`. It returns true only when the text is queued.
    /// With no topic it sends nothing and marks nothing. The default sends nothing.
    fn reminder_stuck(&self, _id: &TaskId, _reminder: &str, _text: &str) -> bool {
        false
    }

    /// The topic sweep (SPEC 28). The adapter queues the close of the topic of each task finished before the window,
    /// at `now_s` Unix seconds, at most a fixed number per call. It returns how many closes it queued.
    fn sweep_finished_topics(&self, _now_s: i64) -> usize {
        0
    }

    /// Queues `text` for the task's topic. Only the test RPC calls it. The default refuses.
    fn queue_text(&self, _id: &TaskId, _text: &str, _alert: bool) -> bool {
        false
    }
}

/// The default. It does nothing, so a daemon without Telegram has no Telegram code on its path.
pub struct NoNotifier;

impl Notifier for NoNotifier {
    fn surface_changed(&self, _id: &TaskId, _title: &str, _phase: Phase) {}
}

/// The phase a topic shows for a lifecycle state.
pub(crate) const fn phase_of(lifecycle: Lifecycle) -> Phase {
    match lifecycle {
        Lifecycle::Open => Phase::Active,
        Lifecycle::Done => Phase::Done,
        Lifecycle::Archived => Phase::Archived,
    }
}

impl Tasks {
    /// Sets the notifier. The daemon calls it once at start.
    #[must_use]
    pub fn with_notifier(self, notifier: Arc<dyn Notifier>) -> Self {
        Self { notifier, ..self }
    }

    /// Queues `text` for the task through the notifier. Returns false when the notifier refuses.
    ///
    /// # Errors
    ///
    /// Fails with the lookup error.
    pub fn queue_notifier_text(&self, selector: &str, text: &str, alert: bool) -> Result<bool, AppError> {
        let task = self.get_task(selector)?;
        Ok(self.notifier.queue_text(&task.id, text, alert))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_lifecycle_has_its_phase() {
        assert_eq!(phase_of(Lifecycle::Open), Phase::Active);
        assert_eq!(phase_of(Lifecycle::Done), Phase::Done);
        assert_eq!(phase_of(Lifecycle::Archived), Phase::Archived);
    }

    #[test]
    fn the_default_notifier_refuses_text() {
        let id = TaskId::from_bytes([1; 16]);
        assert!(!NoNotifier.queue_text(&id, "x", false));
    }
}
