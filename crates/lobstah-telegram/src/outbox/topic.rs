//! Topic calls of the send loop: create, replace a gone topic, rename, close and reopen.
//!
//! A gone topic is replaced at most once per attempt. A replacement is trusted only after a send, an edit, a close or
//! a reopen is confirmed, and then not before `RECREATE_GAP_MS` after it was created. A first topic is trusted at once.
//! A topic-state trigger may replace an untrusted replacement once more after that gap. Text never does.

use lobstah_core::channel::{DONE_PREFIX, Outgoing, Phase, Title};
use lobstah_core::telegram::Class;

use super::{Fail, OutboxRow, RECREATE_GAP_MS, RECREATED_TEXT, SendLoop, Topic};
use crate::cards::parse_keyboard;
use crate::client::BotTransport;
use crate::error::TelegramError;

/// A topic call that asks for the state the topic has is done.
pub(super) fn settled(r: Result<(), TelegramError>) -> Result<(), TelegramError> {
    match r {
        Err(e) if e.class() == Class::AlreadyDone => Ok(()),
        other => other,
    }
}

/// A gone topic after a topic was made in this attempt means: stop, make nothing more.
pub(super) fn gone_again(e: TelegramError) -> Fail {
    if e.class() == Class::TopicGone { Fail::Gone } else { Fail::Telegram(e) }
}

/// Whether a topic is the first of its task or a replacement.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Born {
    First,
    Replacement,
}

impl<T: BotTransport> SendLoop<'_, T> {
    /// A reply that has no task: it goes to the chat and thread the row holds.
    fn send_direct(&self, row: &OutboxRow) -> Result<(), Fail> {
        let text = Outgoing::new(&row.text);
        let Some(card) = self.outbox.card_of(row.id).map_err(|_| Fail::Store)? else {
            return self
                .client
                .send_message(row.chat_id, row.thread_id, &text, !row.alert)
                .map(|_| ())
                .map_err(Fail::from);
        };
        let Some(rows) = parse_keyboard(&card.keyboard) else {
            (self.log)(&format!("telegram: row {} has a keyboard that does not parse, sent without it", row.id));
            return self
                .client
                .send_message(row.chat_id, row.thread_id, &text, !row.alert)
                .map(|_| ())
                .map_err(Fail::from);
        };
        let sent = self.client.send_with_keyboard(row.chat_id, row.thread_id, &text, !row.alert, Some(&rows))?;
        if self.outbox.card_sent(card.card_id, sent.message_id).is_err() {
            (self.log)(&format!("telegram: card {} message id not saved", card.card_id));
        }
        Ok(())
    }

    pub(super) fn send_text(&self, row: &OutboxRow) -> Result<(), Fail> {
        if row.task_id.is_empty() {
            return self.send_direct(row);
        }
        let task = row.task_id.as_str();
        let (topic, made) = match self.topics.topic(task).map_err(|_| Fail::Store)? {
            Some(t) => (t, false),
            None => {
                let (title, phase) = self.topics.task_title(task).map_err(|_| Fail::Store)?.ok_or(Fail::Missing)?;
                (self.create(task, &Title::new(&title, phase), Born::First)?, true)
            }
        };
        let text = Outgoing::new(&row.text);
        let used = match self.client.send_message(self.chat_id, topic.thread_id, &text, !row.alert) {
            Err(e) if e.class() == Class::TopicGone => {
                if made {
                    return Err(Fail::Gone);
                }
                let fresh = self.recreate(task, &topic, &Title::new(&topic.title, Phase::Active), false)?;
                if topic.closed && self.client.close_forum_topic(self.chat_id, fresh.thread_id).is_ok() {
                    self.topics.set_closed(task, true).map_err(|_| Fail::Store)?;
                }
                self.client.send_message(self.chat_id, fresh.thread_id, &text, !row.alert).map_err(gone_again)?;
                fresh
            }
            other => {
                other.map_err(Fail::from)?;
                topic
            }
        };
        self.confirm(task, &used);
        Ok(())
    }

    fn create(&self, task: &str, title: &Title, born: Born) -> Result<Topic, Fail> {
        if !self.state.may_create(task, self.rest.now_ms()) {
            return Err(Fail::Wait);
        }
        let made = self.client.create_forum_topic(self.chat_id, title)?;
        self.state.note_create(task, self.rest.now_ms());
        let ok_at = if born == Born::First { 0 } else { -1 };
        let topic = Topic {
            thread_id: made.thread_id,
            title: title.as_str().to_owned(),
            closed: false,
            created_at_ms: self.rest.now_ms(),
            recreate_ok_at_ms: ok_at,
        };
        self.topics.save_topic(task, &topic).map_err(|_| Fail::Store)?;
        self.state.note_saved(task);
        Ok(topic)
    }

    /// One new topic for a gone one, or `Fail::NoReplace` when the rule refuses. A trusted topic needs its time to pass.
    /// An untrusted replacement is replaced only by a topic-state `trigger`, and only 60 s after it was made.
    /// The row of the old topic stays until the new one is saved over it.
    fn recreate(&self, task: &str, old: &Topic, title: &Title, trigger: bool) -> Result<Topic, Fail> {
        let now = self.rest.now_ms();
        let ok_at = old.recreate_ok_at_ms;
        let allowed =
            if ok_at >= 0 { now >= ok_at } else { trigger && now >= old.created_at_ms.saturating_add(RECREATE_GAP_MS) };
        if !allowed {
            return Err(Fail::NoReplace);
        }
        self.create(task, title, Born::Replacement)
    }

    /// A send or an edit to the topic worked: a replacement may now be replaced once the gap has passed.
    fn confirm(&self, task: &str, topic: &Topic) {
        if topic.recreate_ok_at_ms >= 0 {
            return;
        }
        let at = topic.created_at_ms.saturating_add(RECREATE_GAP_MS);
        if self.topics.set_recreate_ok_at(task, at).is_err() {
            (self.log)(&format!("telegram: the confirm of the topic of task {task} was not saved"));
        }
    }

    fn flip(&self, thread: i64, close: bool) -> Result<(), TelegramError> {
        settled(if close {
            self.client.close_forum_topic(self.chat_id, thread)
        } else {
            self.client.reopen_forum_topic(self.chat_id, thread)
        })
    }

    /// Says in a new topic that it replaces a gone one (SPEC 28, reopening). A failure only logs the task id.
    fn announce(&self, task: &str, topic: &Topic) {
        match self.client.send_message(self.chat_id, topic.thread_id, &Outgoing::new(RECREATED_TEXT), true) {
            Ok(_) => self.confirm(task, topic),
            Err(_) => (self.log)(&format!("telegram: the new topic of task {task} was not told why")),
        }
    }

    /// Creates, renames, closes or reopens the topic so it matches the row. Each store write follows Telegram's reply.
    pub(super) fn sync_topic(&self, row: &OutboxRow, phase: Phase) -> Result<(), Fail> {
        let task = row.task_id.as_str();
        let want = Title::new(&row.text, phase);
        // no-mut: replaced after a gone-topic replacement
        let (mut topic, mut made) = match self.topics.topic(task).map_err(|_| Fail::Store)? {
            Some(t) => (t, false),
            None => (self.create(task, &want, Born::First)?, true),
        };
        if topic.title != want.as_str() {
            match settled(self.client.edit_forum_topic(self.chat_id, topic.thread_id, &want)) {
                Ok(()) => {
                    self.topics.set_title(task, want.as_str()).map_err(|_| Fail::Store)?;
                    want.as_str().clone_into(&mut topic.title);
                    self.confirm(task, &topic);
                }
                Err(e) if e.class() == Class::TopicGone => {
                    if made {
                        return Err(Fail::Gone);
                    }
                    // A reopen drops the tick or the closed flag, so the edit comes first and the flip is skipped.
                    let reopen = !phase.closed()
                        && (topic.closed || (topic.title.starts_with(DONE_PREFIX) && !phase.has_tick()));
                    topic = self.recreate(task, &topic, &want, true)?;
                    made = true;
                    if reopen {
                        self.announce(task, &topic);
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        if topic.closed != phase.closed() {
            match self.flip(topic.thread_id, phase.closed()) {
                Ok(()) => self.confirm(task, &topic),
                Err(e) if e.class() == Class::TopicGone => {
                    if made {
                        return Err(Fail::Gone);
                    }
                    let fresh = self.recreate(task, &topic, &want, true)?;
                    if phase.closed() {
                        self.flip(fresh.thread_id, true).map_err(gone_again)?;
                    } else {
                        self.announce(task, &fresh);
                    }
                }
                Err(e) => return Err(e.into()),
            }
            self.topics.set_closed(task, phase.closed()).map_err(|_| Fail::Store)?;
        }
        Ok(())
    }
}
