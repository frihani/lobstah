//! `TelegramInbound`: the inbound side of the delivery contract over `getUpdates`.
//!
//! The adapter does not run the allowlist. Each event carries the facts that `allow::classify` reads.

use lobstah_core::channel::route::{Content, Kind};
use lobstah_delivery::{ActionId, Batch, DeliveryError, InEvent, InKind, Inbound, MessageRef, SurfaceRef, UserRef};

use crate::client::{BotClient, BotTransport, UPDATES_LIMIT, UPDATES_LIMIT_ONE};
use crate::deliver_error::{mapped, refuse};
use crate::error::TelegramError;
use crate::ids;
use crate::update::Incoming;

/// One long poll reader. The cursor is the next update offset as text.
pub struct TelegramInbound<T> {
    client: BotClient<T>,
}

impl<T: BotTransport> TelegramInbound<T> {
    pub const fn new(client: BotClient<T>) -> Self {
        Self { client }
    }
}

fn tap(i: &Incoming, surface: Option<&SurfaceRef>) -> Option<InKind> {
    let cb = i.callback()?;
    let action = ActionId::parse(cb.data.as_deref()?).ok()?;
    let on = MessageRef { surface: surface?.clone(), id: ids::message(cb.message_id) };
    Some(InKind::Tap { action, on, token: cb.query_id.clone() })
}

fn kind_of(i: &Incoming, surface: Option<&SurfaceRef>) -> Option<InKind> {
    match i.facts.kind {
        Kind::Message => match i.message.content {
            Content::Text => Some(InKind::Text { text: i.text()?.to_owned() }),
            Content::Unsupported => Some(InKind::Unsupported),
            Content::Service => None,
        },
        Kind::EditedMessage => Some(InKind::Edited),
        Kind::CallbackQuery => Some(tap(i, surface).unwrap_or(InKind::Unsupported)),
        Kind::Other => None,
    }
}

/// The neutral event of one update, or `None` for a service message or a kind the bot never asks for.
fn event(i: &Incoming) -> Option<InEvent> {
    let (chat, thread) = match i.callback() {
        Some(c) => (Some(c.chat_id), c.thread_id),
        None => (i.facts.chat_id, i.message.thread_id),
    };
    let surface = chat.map(|c| ids::surface(c, thread.unwrap_or(0)));
    let kind = kind_of(i, surface.as_ref())?;
    let from = i.facts.sender_id.map(UserRef::from_number);
    Some(InEvent { key: i.facts.update_id.to_string(), from, bot: i.facts.sender_is_bot, surface, kind })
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
        let wait = u64::from(wait_s);
        let got = match self.client.get_updates(start, wait, UPDATES_LIMIT) {
            Err(TelegramError::TooLarge) => self.client.get_updates(start, wait, UPDATES_LIMIT_ONE),
            other => other,
        };
        let b = mapped(got)?;
        let next = b.updates.iter().map(|f| f.update_id).max().map_or(start, |m| m.saturating_add(1).max(start));
        let next_cursor = if next == 0 { cursor.map(str::to_owned) } else { Some(ids::cursor(next)) };
        Ok(Batch { events: b.incoming.iter().filter_map(event).collect(), next_cursor })
    }
}
