//! The daemon side of the Telegram outbox: the `Notifier` that queues rows, the store adapter and the wake channel.
//! Text is redacted before it reaches the store. No log line holds text, a title or a token.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lobstah_core::ids::TaskId;
use lobstah_core::task::Lifecycle;
use lobstah_core::telegram::nudge::{SWEEP_MAX, sweep_due};
use lobstah_core::telegram::{MESSAGE_UNITS, Outgoing, Phase, split};
use lobstah_database::{OutboxRow, SqliteStore, TopicRow};
use lobstah_tasks::{Log, Notifier};
use lobstah_telegram::{OutboxStore, Rest, RowKind, StoreFault, Topic, TopicStore};

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The store the send thread reads and writes. The chat id comes from the config.
pub struct Db {
    pub store: Arc<SqliteStore>,
    pub chat_id: i64,
}

fn row_of(r: OutboxRow) -> Option<lobstah_telegram::OutboxRow> {
    Some(lobstah_telegram::OutboxRow {
        id: r.id,
        task_id: r.task_id,
        chat_id: r.chat_id,
        thread_id: r.thread_id,
        step: r.step,
        group_id: r.group_id,
        kind: RowKind::parse(&r.kind)?,
        text: r.text,
        alert: r.alert,
        attempts: r.attempts,
        created_at_ms: r.created_at,
    })
}

impl OutboxStore for Db {
    fn heads_due(&self, now: i64) -> Result<Vec<lobstah_telegram::OutboxRow>, StoreFault> {
        let rows = self.store.telegram_heads_due(now).map_err(|_| StoreFault)?;
        Ok(rows.into_iter().filter_map(row_of).collect())
    }
    fn next_due(&self) -> Result<Option<i64>, StoreFault> {
        self.store.telegram_next_due().map_err(|_| StoreFault)
    }
    fn mark_sent(&self, id: i64) -> Result<(), StoreFault> {
        self.store.telegram_mark_sent(id).map_err(|_| StoreFault)
    }
    fn retry_later(&self, id: i64, attempts: u32, next: i64) -> Result<(), StoreFault> {
        self.store.telegram_retry(id, attempts, next).map_err(|_| StoreFault)
    }
    fn drop_row(&self, id: i64) -> Result<(), StoreFault> {
        self.store.telegram_drop(id).map_err(|_| StoreFault)
    }
    fn drop_group(&self, task: &str, group: i64) -> Result<(), StoreFault> {
        self.store.telegram_drop_group(task, group).map(|_| ()).map_err(|_| StoreFault)
    }
    fn set_step(&self, id: i64, step: u32) -> Result<(), StoreFault> {
        self.store.telegram_set_step(id, step).map_err(|_| StoreFault)
    }
    fn card_of(&self, row_id: i64) -> Result<Option<lobstah_telegram::CardSend>, StoreFault> {
        if let Some((id, keyboard)) = self.store.interaction_row_card(row_id).map_err(|_| StoreFault)? {
            return Ok(Some(lobstah_telegram::CardSend { card_id: -id, keyboard }));
        }
        let found = self.store.telegram_row_card(row_id).map_err(|_| StoreFault)?;
        Ok(found.map(|c| lobstah_telegram::CardSend { card_id: c.card_id, keyboard: c.keyboard }))
    }
    fn card_sent(&self, card_id: i64, message_id: i64) -> Result<(), StoreFault> {
        // A negative card id names an interaction card.
        if card_id < 0 {
            return self.store.interaction_set_message(card_id.saturating_neg(), message_id).map_err(|_| StoreFault);
        }
        self.store.telegram_card_set_message(card_id, message_id).map_err(|_| StoreFault)
    }
}

impl TopicStore for Db {
    fn topic(&self, task: &str) -> Result<Option<Topic>, StoreFault> {
        let found = self.store.telegram_topic(task).map_err(|_| StoreFault)?;
        Ok(found.map(|t| Topic {
            thread_id: t.thread_id,
            title: t.title,
            closed: t.closed,
            created_at_ms: t.created_at,
            recreate_ok_at_ms: t.recreate_ok_at,
        }))
    }
    fn save_topic(&self, task: &str, t: &Topic) -> Result<(), StoreFault> {
        let row = TopicRow {
            chat_id: self.chat_id,
            thread_id: t.thread_id,
            title: t.title.clone(),
            closed: t.closed,
            created_at: t.created_at_ms,
            recreate_ok_at: t.recreate_ok_at_ms,
        };
        self.store.telegram_save_topic(task, &row, now_ms()).map_err(|_| StoreFault)
    }
    fn forget_topic(&self, task: &str) -> Result<(), StoreFault> {
        self.store.telegram_forget_topic(task).map_err(|_| StoreFault)
    }
    fn set_title(&self, task: &str, title: &str) -> Result<(), StoreFault> {
        self.store.telegram_set_title(task, title, now_ms()).map_err(|_| StoreFault)
    }
    fn set_closed(&self, task: &str, closed: bool) -> Result<(), StoreFault> {
        self.store.telegram_set_closed(task, closed, now_ms()).map_err(|_| StoreFault)
    }
    fn set_recreate_ok_at(&self, task: &str, at_ms: i64) -> Result<(), StoreFault> {
        self.store.telegram_set_recreate_ok_at(task, at_ms, now_ms()).map_err(|_| StoreFault)
    }
    fn task_title(&self, task: &str) -> Result<Option<(String, Phase)>, StoreFault> {
        let found = self.store.telegram_task_title(task).map_err(|_| StoreFault)?;
        Ok(found.map(|(title, life)| {
            let phase = match Lifecycle::parse(&life) {
                Some(Lifecycle::Done) => Phase::Done,
                Some(Lifecycle::Archived) => Phase::Archived,
                _ => Phase::Active,
            };
            (title, phase)
        }))
    }
}

/// Real time. A wake on the channel ends a rest early.
pub struct ChannelRest(
    pub Receiver<()>,
    pub Option<crate::telegram_typing::Typing>,
    pub Option<crate::telegram_icon::Icons>,
    pub Option<crate::telegram_card_end::CardEnd>,
);

impl Rest for ChannelRest {
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    fn rest(&self, d: Duration) -> bool {
        let woke = self.wait(d);
        // The sweep runs only after a quiet step, so a wake and its real rows never wait for it.
        if !woke && let Some(typing) = &self.1 {
            typing.tick(now_ms());
        }
        if !woke && let Some(icons) = &self.2 {
            icons.tick(now_ms());
        }
        if !woke && let Some(ends) = &self.3 {
            ends.tick(now_ms());
        }
        woke
    }
}

impl ChannelRest {
    fn wait(&self, d: Duration) -> bool {
        match self.0.recv_timeout(d) {
            Ok(()) => {
                while self.0.try_recv().is_ok() {}
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
            // The sender lives as long as the daemon. A closed channel means shutdown: do not spin.
            Err(RecvTimeoutError::Disconnected) => {
                std::thread::sleep(d);
                false
            }
        }
    }
}

/// Writes outbox rows and wakes the send thread. It never waits on the network.
pub struct Notify {
    pub store: Arc<SqliteStore>,
    pub wake: Sender<()>,
    pub log: Log,
    /// True only for a loopback base: the test RPC may queue text.
    pub allow_text: bool,
    /// The receipt text of SPEC 23.1.
    pub ack_text: String,
    pub chat_id: i64,
    /// How long a permission card stays answerable, in milliseconds.
    pub permission_expiry_ms: i64,
    /// `telegram.permission_cards`. False means no interaction is opened and nothing is sent.
    pub permission_cards: bool,
    /// `recovery.terminal_presence` in seconds. Zero turns presence routing off.
    pub presence_window_s: i64,
    /// `telegram.close_finished_topics_after` in seconds. Zero turns the sweep off.
    pub close_after_s: i64,
}

impl Notify {
    /// Queues a fixed line for the topic of the task. Returns false when the write failed.
    pub fn say(&self, id: &TaskId, text: &str) -> bool {
        self.queue(id, RowKind::Message, &split(&Outgoing::new(text), MESSAGE_UNITS), false)
    }

    /// Queues a fixed line for a thread of the chat. The row has no task. Returns false when the write failed.
    pub fn reply(&self, thread_id: i64, text: &str) -> bool {
        self.reply_out(thread_id, &Outgoing::new(text))
    }

    /// Queues text that has already passed redaction for a thread of the chat. It does not redact again.
    pub fn reply_out(&self, thread_id: i64, text: &Outgoing) -> bool {
        match self.store.telegram_enqueue_direct(self.chat_id, thread_id, text, now_ms()) {
            Ok(()) => {
                let _ = self.wake.send(());
                true
            }
            Err(_) => {
                (self.log)(&format!("telegram: reply write failed for thread {thread_id}"));
                false
            }
        }
    }

    /// Queues a fixed line with a keyboard for a thread of the chat. The labels are already redacted.
    pub fn card(&self, thread_id: i64, text: &str, keyboard: &str, card_id: i64) -> bool {
        let line = Outgoing::new(text);
        match self.store.telegram_enqueue_card(self.chat_id, thread_id, &line, keyboard, card_id, now_ms()) {
            Ok(()) => {
                let _ = self.wake.send(());
                true
            }
            Err(_) => false,
        }
    }

    fn queue(&self, task: &TaskId, kind: RowKind, chunks: &[Outgoing], alert: bool) -> bool {
        self.queue_keyed(task, kind, chunks, None, alert)
    }

    pub(crate) fn queue_keyed(
        &self,
        task: &TaskId,
        kind: RowKind,
        chunks: &[Outgoing],
        key: Option<&str>,
        alert: bool,
    ) -> bool {
        match self.store.telegram_enqueue(task.as_str(), kind.as_str(), chunks, key, alert, now_ms()) {
            Ok(done) => {
                if !done.dropped.is_empty() {
                    (self.log)(&format!("telegram: outbox full for task {task}, dropped rows {:?}", done.dropped));
                }
                let _ = self.wake.send(());
                true
            }
            Err(_) => {
                (self.log)(&format!("telegram: outbox write failed for task {task}"));
                false
            }
        }
    }
}

impl Notifier for Notify {
    fn topic_changed(&self, id: &TaskId, title: &str, phase: Phase) {
        self.queue(id, RowKind::Topic(phase), &[Outgoing::new(title)], false);
    }

    fn topic_adopted(&self, id: &TaskId, thread: i64, title: &str, phase: Phase) {
        match self.store.telegram_adopt_topic(id.as_str(), self.chat_id, thread, now_ms()) {
            Ok(true) => {}
            Ok(false) => (self.log)(&format!("telegram: thread {thread} was not bound, task {id} gets its own topic")),
            Err(_) => (self.log)(&format!("telegram: bind failed, task {id} gets its own topic")),
        }
        self.topic_changed(id, title, phase);
    }

    fn task_deleted(&self, id: &TaskId, title: &str) {
        match self.store.telegram_queue_farewell(id.as_str(), &Outgoing::new(title), now_ms()) {
            Ok(true) => {
                let _ = self.wake.send(());
            }
            Ok(false) => {}
            Err(_) => (self.log)(&format!("telegram: farewell write failed for task {id}")),
        }
    }

    fn input_delivered(&self, id: &TaskId) {
        self.queue(id, RowKind::Message, &split(&Outgoing::new(&self.ack_text), MESSAGE_UNITS), false);
    }

    fn input_failed(&self, id: &TaskId, lost: bool) {
        self.say(id, if lost { crate::telegram_handler::PASTE_LOST } else { crate::telegram_handler::PASTE_FAILED });
    }

    fn reply_completed(&self, id: &TaskId, text: &str, key: &str) {
        self.mirror_reply(id, text, key);
    }

    fn turn_failed(&self, id: &TaskId, key: &str) {
        self.mirror_error(id, key);
    }

    fn permission_requested(
        &self,
        id: &TaskId,
        session: &str,
        tool: &str,
        detail: &str,
    ) -> Option<lobstah_tasks::Opened> {
        self.open_permission(id, session, tool, detail)
    }

    fn question_requested(
        &self,
        id: &TaskId,
        session: &str,
        question: &str,
        options: &[(String, String)],
    ) -> Option<lobstah_tasks::Opened> {
        self.open_question(id, session, question, options)
    }

    fn plan_requested(&self, id: &TaskId, session: &str, path: &str, plan: &str) -> Option<lobstah_tasks::Opened> {
        self.open_plan(id, session, path, plan)
    }

    fn plan_at_terminal(&self, id: &TaskId, session: &str) {
        self.note_plan(id, session);
    }

    fn question_at_terminal(&self, id: &TaskId, session: &str, question: &str) {
        self.note_question(id, session, question);
    }

    fn presence_window_s(&self) -> i64 {
        self.presence_window()
    }

    fn permission_at_terminal(&self, id: &TaskId, session: &str, tool: &str, detail: &str) {
        self.note_permission(id, session, tool, detail);
    }

    fn pending_card(&self, id: i64) -> Option<(TaskId, String, i64)> {
        self.pending_card_of(id)
    }

    fn hand_over(&self, id: i64, now_ms: i64) -> bool {
        self.hand_over_row(id, now_ms)
    }

    fn interaction_outcome(&self, id: i64) -> lobstah_tasks::Outcome {
        self.outcome_of(id)
    }

    fn turn_ended(&self, id: &TaskId) {
        if self.store.interaction_cancel_task(id.as_str(), now_ms()).is_err() {
            (self.log)("telegram: interactions not cancelled");
        }
    }

    fn reminder_stuck(&self, id: &TaskId, reminder: &str, text: &str) -> bool {
        if !matches!(self.store.telegram_topic(id.as_str()), Ok(Some(_))) {
            return false;
        }
        if !self.queue(id, RowKind::Message, &split(&Outgoing::new(text), MESSAGE_UNITS), true) {
            return false;
        }
        if !matches!(self.store.reminder_mark_stuck(reminder, &crate::timefmt::now_rfc3339()), Ok(true)) {
            (self.log)(&format!("telegram: the nudge of task {id} was queued but not marked"));
        }
        true
    }

    fn sweep_finished_topics(&self, now_s: i64) -> usize {
        if self.close_after_s <= 0 {
            return 0;
        }
        let Ok(found) = self.store.finished_open_topics() else {
            (self.log)("telegram: the topic sweep could not read the topics");
            return 0;
        };
        let due = found.into_iter().filter(|f| {
            let lifecycle = if f.lifecycle == "ARCHIVED" { Lifecycle::Archived } else { Lifecycle::Done };
            lobstah_core::search::epoch_secs(&f.finished_at)
                .is_some_and(|at| sweep_due(lifecycle, at, now_s, self.close_after_s))
        });
        let mut queued = 0; // no-mut: counts the closes that were queued
        for f in due.take(SWEEP_MAX) {
            let Ok(id) = TaskId::parse(&f.task_id) else { continue };
            if self.queue(&id, RowKind::Topic(Phase::Archived), &[Outgoing::new(&f.title)], false) {
                queued += 1;
            }
        }
        queued
    }

    fn queue_text(&self, id: &TaskId, text: &str, alert: bool) -> bool {
        self.allow_text && self.queue(id, RowKind::Message, &split(&Outgoing::new(text), MESSAGE_UNITS), alert)
    }
}
