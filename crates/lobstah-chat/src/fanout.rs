//! The `Notifier` for every enabled channel. One event writes the same outbox rows once per channel.
//!
//! Per-channel values (`FanChannel`) carry the text limit, the store, the wake, the fixed texts and the `Cards` of the channel.
//! `Cards` is per channel: the permission, question and plan flows are in `cards`. `Reminders` (reminder
//! marks, the finished-surface read) stays in the tool. A store fault on one channel never stops the next channel.

use std::sync::Arc;

use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::nudge::{SWEEP_MAX, sweep_due};
use lobstah_core::channel::{Outgoing, Phase, split};
use lobstah_core::ids::TaskId;
use lobstah_core::task::Lifecycle;
use lobstah_delivery::{Limits, SurfaceRef};
use lobstah_tasks::{
    AppError, ChannelInteractionEnds, ChannelOutbox, ChannelSurfaces, Enqueued, Log, NewRows, Notifier, Opened, Outcome,
};

use crate::sender::RowKind;

/// The one line of an error alert. It holds no detail from the system.
pub const ERROR_ALERT: &str = "Claude stopped with an error. Open the task to check it.";
/// The line a topic gets when its task is marked done.
pub const DONE_TEXT: &str = "Task marked done.";

/// The store calls `Fanout` makes. Any `ChannelStore` implements it.
pub trait FanStore: Send + Sync {
    /// Queues the rows of one message.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn enqueue(
        &self,
        channel: &ChannelName,
        task_id: &str,
        rows: &NewRows<'_>,
        now_ms: i64,
    ) -> Result<Enqueued, AppError>;
    /// Queues the farewell of a deleted task. True when a row was queued.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn farewell(&self, channel: &ChannelName, task_id: &str, title: &Outgoing, now_ms: i64) -> Result<bool, AppError>;
    /// True when the task has a surface row in the channel. A read fault counts as no.
    fn has_surface(&self, channel: &ChannelName, task_id: &str) -> bool;
    /// Binds the task to an existing place. True when it was bound.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn adopt(&self, task_id: &str, at: &SurfaceRef, now_ms: i64) -> Result<bool, AppError>;
    /// Cancels the pending interactions of the task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn cancel_task(&self, channel: &ChannelName, task_id: &str, now_ms: i64) -> Result<usize, AppError>;
}

impl<T: ChannelSurfaces + ChannelOutbox + ChannelInteractionEnds + Send + Sync> FanStore for T {
    fn enqueue(
        &self,
        channel: &ChannelName,
        task_id: &str,
        rows: &NewRows<'_>,
        now_ms: i64,
    ) -> Result<Enqueued, AppError> {
        self.outbox_enqueue(channel, task_id, rows, now_ms)
    }
    fn farewell(&self, channel: &ChannelName, task_id: &str, title: &Outgoing, now_ms: i64) -> Result<bool, AppError> {
        self.outbox_queue_farewell(channel, task_id, title, now_ms)
    }
    fn has_surface(&self, channel: &ChannelName, task_id: &str) -> bool {
        matches!(self.surface(channel, task_id), Ok(Some(_)))
    }
    fn adopt(&self, task_id: &str, at: &SurfaceRef, now_ms: i64) -> Result<bool, AppError> {
        self.adopt_surface(task_id, at, now_ms)
    }
    fn cancel_task(&self, channel: &ChannelName, task_id: &str, now_ms: i64) -> Result<usize, AppError> {
        self.interaction_cancel_task(channel, task_id, now_ms)
    }
}

/// The interaction and card flows of one channel. The permission, question and plan flows are in `cards`.
/// Every default matches the `Notifier` default.
pub trait Cards: Send + Sync {
    fn permission_requested(&self, _id: &TaskId, _session: &str, _tool: &str, _detail: &str) -> Option<Opened> {
        None
    }
    fn question_requested(
        &self,
        _id: &TaskId,
        _session: &str,
        _question: &str,
        _options: &[(String, String)],
    ) -> Option<Opened> {
        None
    }
    fn plan_requested(&self, _id: &TaskId, _session: &str, _path: &str, _plan: &str) -> Option<Opened> {
        None
    }
    fn plan_at_terminal(&self, _id: &TaskId, _session: &str) {}
    fn question_at_terminal(&self, _id: &TaskId, _session: &str, _question: &str) {}
    fn permission_at_terminal(&self, _id: &TaskId, _session: &str, _tool: &str, _detail: &str) {}
    fn presence_window_s(&self) -> i64 {
        0
    }
    fn pending_card(&self, _id: i64) -> Option<(TaskId, String, i64)> {
        None
    }
    fn hand_over(&self, _id: i64, _now_ms: i64) -> bool {
        false
    }
    fn interaction_outcome(&self, _id: i64) -> Outcome {
        Outcome::NoDecision
    }
}

/// A finished task whose surface is still open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finished {
    pub task_id: String,
    pub title: String,
    /// `ARCHIVED` or `DONE`.
    pub lifecycle: String,
    pub finished_at: String,
}

/// The reminder rows and the finished-surface read. They are not channel data, so they stay in the tool.
pub trait Reminders: Send + Sync {
    /// Marks reminder `reminder` as nudged. True when the row changed.
    fn mark_stuck(&self, reminder: &str) -> bool;
    /// The finished tasks with an open surface, oldest first. `None` when the read failed.
    fn finished_open(&self) -> Option<Vec<Finished>>;
}

/// One enabled channel: its name, what it can take and the values that build its rows.
pub struct FanChannel {
    pub name: ChannelName,
    /// The word that starts each log line of this channel.
    pub label: String,
    /// The word this channel uses for one task place in log lines.
    pub place_word: String,
    /// `limits.max_text` is the unit count of one message chunk.
    pub limits: Limits,
    pub store: Arc<dyn FanStore>,
    /// Wakes the send thread of the channel.
    pub wake: Box<dyn Fn() + Send + Sync>,
    pub log: Log,
    /// The receipt text of an input that reached Claude.
    pub ack_text: String,
    pub paste_failed: String,
    pub paste_lost: String,
    /// True only for a test base: `queue_text` may queue.
    pub allow_text: bool,
    /// Seconds after which a finished surface closes. Zero turns the sweep off.
    pub close_after_s: i64,
    /// Where a thread number of `surface_adopted` binds. `None`: the channel has no such thread and gives its own.
    pub place: Option<Box<dyn Fn(i64) -> SurfaceRef + Send + Sync>>,
    /// The card flows of this channel. `None`: it shows no card.
    pub cards: Option<Arc<dyn Cards>>,
}

/// The `Notifier` over every enabled channel.
pub struct Fanout {
    channels: Vec<FanChannel>,
    cards: Option<Arc<dyn Cards>>,
    reminders: Arc<dyn Reminders>,
    now_ms: fn() -> i64,
}

impl Fanout {
    #[must_use]
    pub fn new(channels: Vec<FanChannel>, reminders: Arc<dyn Reminders>, now_ms: fn() -> i64) -> Self {
        let cards = crate::cards::Multi::join(channels.iter().filter_map(|c| c.cards.clone()).collect());
        Self { channels, cards, reminders, now_ms }
    }

    fn note(ch: &FanChannel, line: &str) {
        (ch.log)(&format!("{}: {line}", ch.label));
    }

    fn chunks(ch: &FanChannel, text: &str) -> Vec<Outgoing> {
        split(&Outgoing::new(text), ch.limits.max_text)
    }

    fn queue_keyed(
        &self,
        ch: &FanChannel,
        task: &TaskId,
        kind: RowKind,
        chunks: &[Outgoing],
        key: Option<&str>,
        alert: bool,
    ) -> bool {
        let rows = NewRows { kind: kind.as_str(), chunks, key, alert };
        match ch.store.enqueue(&ch.name, task.as_str(), &rows, (self.now_ms)()) {
            Ok(done) => {
                if !done.dropped.is_empty() {
                    Self::note(ch, &format!("outbox full for task {task}, dropped rows {:?}", done.dropped));
                }
                (ch.wake)();
                true
            }
            Err(_) => {
                Self::note(ch, &format!("outbox write failed for task {task}"));
                false
            }
        }
    }

    fn queue(&self, ch: &FanChannel, task: &TaskId, kind: RowKind, chunks: &[Outgoing], alert: bool) -> bool {
        self.queue_keyed(ch, task, kind, chunks, None, alert)
    }

    fn say(&self, ch: &FanChannel, id: &TaskId, text: &str) {
        self.queue(ch, id, RowKind::Message, &Self::chunks(ch, text), false);
    }

    fn sweep_one(&self, ch: &FanChannel, now_s: i64) -> usize {
        if ch.close_after_s <= 0 {
            return 0;
        }
        let Some(found) = self.reminders.finished_open() else {
            Self::note(ch, &format!("the {0} sweep could not read the {0}s", ch.place_word));
            return 0;
        };
        let due = found.into_iter().filter(|f| {
            let lifecycle = if f.lifecycle == "ARCHIVED" { Lifecycle::Archived } else { Lifecycle::Done };
            lobstah_core::search::epoch_secs(&f.finished_at)
                .is_some_and(|at| sweep_due(lifecycle, at, now_s, ch.close_after_s))
        });
        due.take(SWEEP_MAX)
            .filter(|f| {
                let Ok(id) = TaskId::parse(&f.task_id) else { return false };
                self.queue(ch, &id, RowKind::Surface(Phase::Archived), &[Outgoing::new(&f.title)], false)
            })
            .count()
    }
}

impl Notifier for Fanout {
    fn surface_changed(&self, id: &TaskId, title: &str, phase: Phase) {
        for ch in &self.channels {
            self.queue(ch, id, RowKind::Surface(phase), &[Outgoing::new(title)], false);
        }
    }

    fn surface_adopted(&self, id: &TaskId, thread: i64, title: &str, phase: Phase) {
        for ch in &self.channels {
            let Some(place) = &ch.place else { continue };
            match ch.store.adopt(id.as_str(), &place(thread), (self.now_ms)()) {
                Ok(true) => {}
                Ok(false) => {
                    Self::note(ch, &format!("thread {thread} was not bound, task {id} gets its own {}", ch.place_word));
                }
                Err(_) => Self::note(ch, &format!("bind failed, task {id} gets its own {}", ch.place_word)),
            }
        }
        self.surface_changed(id, title, phase);
    }

    fn task_done(&self, id: &TaskId) {
        for ch in &self.channels {
            self.say(ch, id, DONE_TEXT);
        }
    }

    fn task_deleted(&self, id: &TaskId, title: &str) {
        for ch in &self.channels {
            match ch.store.farewell(&ch.name, id.as_str(), &Outgoing::new(title), (self.now_ms)()) {
                Ok(true) => (ch.wake)(),
                Ok(false) => {}
                Err(_) => Self::note(ch, &format!("farewell write failed for task {id}")),
            }
        }
    }

    fn input_delivered(&self, id: &TaskId) {
        for ch in &self.channels {
            self.say(ch, id, &ch.ack_text);
        }
    }

    fn input_failed(&self, id: &TaskId, lost: bool) {
        for ch in &self.channels {
            self.say(ch, id, if lost { &ch.paste_lost } else { &ch.paste_failed });
        }
    }

    fn reply_completed(&self, id: &TaskId, text: &str, key: &str) {
        if text.trim().is_empty() {
            return;
        }
        for ch in &self.channels {
            let chunks = Self::chunks(ch, text);
            if !chunks.is_empty() {
                self.queue_keyed(ch, id, RowKind::Message, &chunks, Some(key), false);
            }
        }
    }

    fn turn_failed(&self, id: &TaskId, key: &str) {
        for ch in &self.channels {
            self.queue_keyed(ch, id, RowKind::Message, &[Outgoing::new(ERROR_ALERT)], Some(key), true);
        }
    }

    fn permission_requested(&self, id: &TaskId, session: &str, tool: &str, detail: &str) -> Option<Opened> {
        self.cards.as_ref()?.permission_requested(id, session, tool, detail)
    }

    fn question_requested(
        &self,
        id: &TaskId,
        session: &str,
        question: &str,
        options: &[(String, String)],
    ) -> Option<Opened> {
        self.cards.as_ref()?.question_requested(id, session, question, options)
    }

    fn plan_requested(&self, id: &TaskId, session: &str, path: &str, plan: &str) -> Option<Opened> {
        self.cards.as_ref()?.plan_requested(id, session, path, plan)
    }

    fn plan_at_terminal(&self, id: &TaskId, session: &str) {
        if let Some(c) = &self.cards {
            c.plan_at_terminal(id, session);
        }
    }

    fn question_at_terminal(&self, id: &TaskId, session: &str, question: &str) {
        if let Some(c) = &self.cards {
            c.question_at_terminal(id, session, question);
        }
    }

    fn permission_at_terminal(&self, id: &TaskId, session: &str, tool: &str, detail: &str) {
        if let Some(c) = &self.cards {
            c.permission_at_terminal(id, session, tool, detail);
        }
    }

    fn presence_window_s(&self) -> i64 {
        self.cards.as_ref().map_or(0, |c| c.presence_window_s())
    }

    fn pending_card(&self, id: i64) -> Option<(TaskId, String, i64)> {
        self.cards.as_ref()?.pending_card(id)
    }

    fn hand_over(&self, id: i64, now_ms: i64) -> bool {
        self.cards.as_ref().is_some_and(|c| c.hand_over(id, now_ms))
    }

    fn interaction_outcome(&self, id: i64) -> Outcome {
        self.cards.as_ref().map_or(Outcome::NoDecision, |c| c.interaction_outcome(id))
    }

    fn turn_ended(&self, id: &TaskId) {
        for ch in &self.channels {
            if ch.store.cancel_task(&ch.name, id.as_str(), (self.now_ms)()).is_err() {
                Self::note(ch, "interactions not cancelled");
            }
        }
    }

    fn reminder_stuck(&self, id: &TaskId, reminder: &str, text: &str) -> bool {
        let queued = self
            .channels
            .iter()
            .filter(|ch| ch.store.has_surface(&ch.name, id.as_str()))
            .filter(|ch| self.queue(ch, id, RowKind::Message, &Self::chunks(ch, text), true))
            .count();
        if queued == 0 {
            return false;
        }
        if !self.reminders.mark_stuck(reminder)
            && let Some(ch) = self.channels.first()
        {
            Self::note(ch, &format!("the nudge of task {id} was queued but not marked"));
        }
        true
    }

    fn sweep_finished_topics(&self, now_s: i64) -> usize {
        self.channels.iter().map(|ch| self.sweep_one(ch, now_s)).sum()
    }

    fn queue_text(&self, id: &TaskId, text: &str, alert: bool) -> bool {
        self.channels
            .iter()
            .filter(|ch| ch.allow_text)
            .filter(|ch| self.queue(ch, id, RowKind::Message, &Self::chunks(ch, text), alert))
            .count()
            > 0
    }
}
