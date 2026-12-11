//! The daemon side of the Telegram outbox: the `Notifier` that queues rows, the store adapter and the wake channel.
//! Text is redacted before it reaches the store. No log line holds text, a title or a token.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lobstah_chat::fanout::{Cards, FanChannel, FanStore, Fanout, Finished, Reminders};
use lobstah_chat::sender::{Rest, RowKind};
use lobstah_core::channel::{MESSAGE_UNITS, Outgoing, TITLE_UNITS, split};
use lobstah_core::ids::TaskId;
use lobstah_database::SqliteStore;
use lobstah_delivery::Limits;
use lobstah_tasks::{ChannelOutbox, Log, NewRows, Opened, Outcome};
use lobstah_telegram::callback::DATA_MAX;
use lobstah_telegram::ids;
use lobstah_telegram::photo_rules::{CAPTION_UNITS, MAX_PHOTO_BYTES};

mod db;

pub(crate) use crate::telegram_rows::target;
pub use db::Db;

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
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
        let chunks = split(&Outgoing::new(text), MESSAGE_UNITS);
        let rows = NewRows { kind: RowKind::Message.as_str(), chunks: &chunks, key: None, alert: false };
        match self.store.outbox_enqueue(&ids::CHANNEL, id.as_str(), &rows, now_ms()) {
            Ok(done) => {
                if !done.dropped.is_empty() {
                    (self.log)(&format!("telegram: outbox full for task {id}, dropped rows {:?}", done.dropped));
                }
                let _ = self.wake.send(());
                true
            }
            Err(_) => {
                (self.log)(&format!("telegram: outbox write failed for task {id}"));
                false
            }
        }
    }

    /// Queues a fixed line for a thread of the chat. The row has no task. Returns false when the write failed.
    pub fn reply(&self, thread_id: i64, text: &str) -> bool {
        self.reply_out(thread_id, &Outgoing::new(text))
    }

    /// Queues text that has already passed redaction for a thread of the chat. It does not redact again.
    pub fn reply_out(&self, thread_id: i64, text: &Outgoing) -> bool {
        match self.store.outbox_enqueue_direct(&target(self.chat_id, thread_id), text, now_ms()) {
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
        match self.store.outbox_enqueue_card(&target(self.chat_id, thread_id), &line, keyboard, card_id, now_ms()) {
            Ok(()) => {
                let _ = self.wake.send(());
                true
            }
            Err(_) => false,
        }
    }
}

/// The card flows of the Telegram channel. They stay in the tool until the card slices move.
impl Cards for Notify {
    fn permission_requested(&self, id: &TaskId, session: &str, tool: &str, detail: &str) -> Option<Opened> {
        self.open_permission(id, session, tool, detail)
    }

    fn question_requested(
        &self,
        id: &TaskId,
        session: &str,
        question: &str,
        options: &[(String, String)],
    ) -> Option<Opened> {
        self.open_question(id, session, question, options)
    }

    fn plan_requested(&self, id: &TaskId, session: &str, path: &str, plan: &str) -> Option<Opened> {
        self.open_plan(id, session, path, plan)
    }

    fn plan_at_terminal(&self, id: &TaskId, session: &str) {
        self.note_plan(id, session);
    }

    fn question_at_terminal(&self, id: &TaskId, session: &str, question: &str) {
        self.note_question(id, session, question);
    }

    fn permission_at_terminal(&self, id: &TaskId, session: &str, tool: &str, detail: &str) {
        self.note_permission(id, session, tool, detail);
    }

    fn presence_window_s(&self) -> i64 {
        self.presence_window()
    }

    fn pending_card(&self, id: i64) -> Option<(TaskId, String, i64)> {
        self.pending_card_of(id)
    }

    fn hand_over(&self, id: i64, now_ms: i64) -> bool {
        self.hand_over_row(id, now_ms)
    }

    fn interaction_outcome(&self, id: i64) -> Outcome {
        self.outcome_of(id)
    }
}

/// The reminder mark and the finished-topic read, over the daemon store.
struct StoreMarks(Arc<SqliteStore>);

impl Reminders for StoreMarks {
    fn mark_stuck(&self, reminder: &str) -> bool {
        matches!(self.0.reminder_mark_stuck(reminder, &crate::timefmt::now_rfc3339()), Ok(true))
    }

    fn finished_open(&self) -> Option<Vec<Finished>> {
        let found = self.0.finished_open_topics().ok()?;
        Some(
            found
                .into_iter()
                .map(|f| Finished {
                    task_id: f.task_id,
                    title: f.title,
                    lifecycle: f.lifecycle,
                    finished_at: f.finished_at,
                })
                .collect(),
        )
    }
}

/// Copy of the private `LIMITS` in `crates/lobstah-telegram/src/deliver.rs`; only `max_text` is read by `Fanout`.
const LIMITS: Limits = Limits {
    max_text: MESSAGE_UNITS,
    max_title: TITLE_UNITS,
    max_caption: CAPTION_UNITS,
    max_file_bytes: MAX_PHOTO_BYTES,
    max_action_id: DATA_MAX,
    min_send_gap_ms: 0,
    typing: true,
    state_icon: true,
    command_menu: true,
    edit: false,
    files_in: false,
    files_out: true,
};

impl Notify {
    /// The `Notifier` of the daemon: one `Fanout` with the Telegram channel.
    pub fn fanout(self: &Arc<Self>) -> Arc<Fanout> {
        let wake = self.wake.clone();
        let chat_id = self.chat_id;
        let channel = FanChannel {
            name: ids::CHANNEL,
            label: "telegram".to_owned(),
            place_word: "topic".to_owned(),
            limits: LIMITS,
            store: Arc::clone(&self.store) as Arc<dyn FanStore>,
            wake: Box::new(move || {
                let _ = wake.send(());
            }),
            log: crate::daemon::log_sink(),
            ack_text: self.ack_text.clone(),
            paste_failed: crate::telegram_handler::PASTE_FAILED.to_owned(),
            paste_lost: crate::telegram_handler::PASTE_LOST.to_owned(),
            allow_text: self.allow_text,
            close_after_s: self.close_after_s,
            place: Some(Box::new(move |thread| ids::surface(chat_id, thread))),
        };
        let cards = Arc::clone(self) as Arc<dyn Cards>;
        let marks = Arc::new(StoreMarks(Arc::clone(&self.store)));
        Arc::new(Fanout::new(vec![channel], Some(cards), marks, now_ms))
    }
}
