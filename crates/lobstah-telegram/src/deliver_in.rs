//! `TelegramInbound`: the inbound side of the delivery contract over `getUpdates`.
//!
//! The adapter does not run the allowlist. Each update with an integer id is an event, so the allowlist sees it.
//! A service message and a kind the bot never asks for are `InKind::Ignored`. Only a malformed item is `Skipped`.
//! A reply over the size cap is retried with limit 1. If one update alone is over it, the batch skips it.

use std::sync::{Arc, Mutex, PoisonError};

use lobstah_core::channel::route::{Content, Kind};
use lobstah_delivery::{
    ActionId, Batch, DeliveryError, InEvent, InKind, Inbound, MessageRef, SkipWhy, Skipped, SurfaceRef, UserRef,
};

use crate::client::{BotClient, BotTransport, UPDATES_LIMIT, UPDATES_LIMIT_ONE};
use crate::deliver_error::{map_error, refuse};
use crate::error::TelegramError;
use crate::ids;
use crate::update::Incoming;

/// The updates of the last poll, as the Bot API gave them. The tool handler still reads the full update, so it
/// finds it here by the event key. The next poll replaces the content, so it never holds more than one batch.
#[derive(Default)]
pub struct Stash(Mutex<Vec<Incoming>>);

impl Stash {
    fn clear(&self) {
        self.set(Vec::new());
    }

    /// Replaces the content. A poll does it; a test fills the stash with it.
    pub fn set(&self, updates: Vec<Incoming>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = updates;
    }

    /// The update of `key` in the last batch.
    #[must_use]
    pub fn find(&self, key: &str) -> Option<Incoming> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.iter().find(|i| i.facts.update_id.to_string() == key).cloned()
    }
}

/// One long poll reader. The cursor is the next update offset as text.
pub struct TelegramInbound<T> {
    client: BotClient<T>,
    stash: Option<Arc<Stash>>,
}

impl<T: BotTransport> TelegramInbound<T> {
    pub const fn new(client: BotClient<T>) -> Self {
        Self { client, stash: None }
    }

    /// As `new`, and each batch is also kept in `stash`.
    pub const fn with_stash(client: BotClient<T>, stash: Arc<Stash>) -> Self {
        Self { client, stash: Some(stash) }
    }
}

fn tap(i: &Incoming, surface: Option<&SurfaceRef>) -> Option<InKind> {
    let cb = i.callback()?;
    let on = MessageRef { surface: surface?.clone(), id: ids::message(cb.message_id) };
    let token = cb.query_id.clone();
    Some(match cb.data.as_deref().map(ActionId::parse) {
        Some(Ok(action)) => InKind::Tap { action, on, token },
        _ => InKind::BadTap { on, token },
    })
}

fn kind_of(i: &Incoming, surface: Option<&SurfaceRef>) -> InKind {
    match i.facts.kind {
        Kind::Message => match i.message.content {
            Content::Text => i.text().map_or(InKind::Ignored, |t| InKind::Text { text: t.to_owned() }),
            Content::Unsupported => InKind::Unsupported,
            Content::Service => InKind::Ignored,
        },
        Kind::EditedMessage => InKind::Edited,
        Kind::CallbackQuery => tap(i, surface).unwrap_or(InKind::Ignored),
        Kind::Other => InKind::Ignored,
    }
}

/// The neutral event of one update. The allowlist decides on it later.
fn event(i: &Incoming) -> InEvent {
    let (chat, thread) = match i.callback() {
        Some(c) => (Some(c.chat_id), c.thread_id),
        None => (i.facts.chat_id, i.message.thread_id),
    };
    let surface = chat.map(|c| ids::surface(c, thread.unwrap_or(0)));
    let from = i.facts.sender_id.map(UserRef::from_number);
    let key = i.facts.update_id.to_string();
    let kind = kind_of(i, surface.as_ref());
    let after = Some(ids::cursor(i.facts.update_id.saturating_add(1)));
    InEvent { key, from, bot: i.facts.sender_is_bot, surface, kind, after }
}

/// A poll failure. Only a 409 waits the cap. Any other refused call waits a backoff step, as the old loop did.
/// A `Down` text starts with `getUpdates failed: `, so the loop's log line names the call.
fn poll_error(e: &TelegramError) -> DeliveryError {
    let down = |why: String| DeliveryError::Down(format!("getUpdates failed: {why}"));
    match (e, map_error(e)) {
        (TelegramError::Api { code: 409, .. }, d) => d,
        (TelegramError::Api { .. }, DeliveryError::Rejected(why)) => down(why),
        (_, DeliveryError::Down(why)) => down(why),
        (_, d) => d,
    }
}

/// One update alone is over the size cap. At offset 0 the id is unknown, so the cursor cannot move past it.
fn oversize(start: i64) -> Batch {
    let skipped = vec![Skipped { key: start.to_string(), from: None, why: SkipWhy::TooLarge }];
    let next_cursor = (start != 0).then(|| ids::cursor(start.saturating_add(1)));
    Batch { events: Vec::new(), skipped, next_cursor }
}

impl<T: BotTransport + Send> Inbound for TelegramInbound<T> {
    fn poll(&mut self, cursor: Option<&str>, wait_s: u32) -> Result<Batch, DeliveryError> {
        let start = match cursor {
            None => 0,
            Some(c) => match ids::offset(c) {
                Some(n) => n,
                None => return refuse("the cursor is not a number"),
            },
        };
        if let Some(stash) = &self.stash {
            stash.clear();
        }
        let wait = u64::from(wait_s);
        let got = match self.client.get_updates(start, wait, UPDATES_LIMIT) {
            Err(TelegramError::TooLarge) => self.client.get_updates(start, wait, UPDATES_LIMIT_ONE),
            other => other,
        };
        let b = match got {
            Err(TelegramError::TooLarge) => return Ok(oversize(start)),
            other => other.map_err(|e| poll_error(&e))?,
        };
        if let Some(stash) = &self.stash {
            stash.set(b.incoming.clone());
        }
        let next = b.updates.iter().map(|f| f.update_id).max().map_or(start, |m| m.saturating_add(1).max(start));
        let next_cursor = if next == 0 { cursor.map(str::to_owned) } else { Some(ids::cursor(next)) };
        let events = b.incoming.iter().map(event).collect();
        let malformed = |_| Skipped { key: String::new(), from: None, why: SkipWhy::Malformed };
        let skipped = (0..b.skipped).map(malformed).collect();
        Ok(Batch { events, skipped, next_cursor })
    }
}
