//! The allowlist of one channel: who may speak, and from where. It reads neutral fields of `InEvent` only.
//!
//! It runs once per event, in `EventHandler::admit`, before any routing. A zero or unset identity admits nothing.
//! Every kind of event passes it, a service or other non-message event too. The reasons are fixed texts.

use lobstah_core::channel::ids::{AreaId, UserRef};
use lobstah_delivery::{InEvent, InKind};

use super::Admit;

const NOT_SET: &str = "user_id or chat_id is not set";
const KIND: &str = "kind not handled";
const NO_SENDER: &str = "no sender";
const BOT: &str = "bot sender";
const NO_PLACE: &str = "no chat";
const WRONG_USER: &str = "sender not allowed";
const WRONG_AREA: &str = "chat not allowed";

/// The one allowed sender and the one allowed area. `None` means not configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allow {
    /// The allowed sender.
    pub user: Option<UserRef>,
    /// The allowed group chat or channel.
    pub area: Option<AreaId>,
}

/// An item the adapter could name no sender and no place for: not a message the bot can act on.
fn is_other(event: &InEvent) -> bool {
    matches!(event.kind, InKind::Ignored) && event.from.is_none() && event.surface.is_none()
}

impl Allow {
    /// The decision for one event. Both the sender and the area must match, and a bot never does.
    #[must_use]
    pub fn decide(&self, event: &InEvent) -> Admit {
        let (Some(user), Some(area)) = (&self.user, &self.area) else { return Admit::Drop(NOT_SET) };
        if matches!(event.kind, InKind::Edited) || is_other(event) {
            return Admit::Drop(KIND);
        }
        let Some(sender) = &event.from else { return Admit::Drop(NO_SENDER) };
        if event.bot {
            return Admit::Drop(BOT);
        }
        let Some(at) = &event.surface else { return Admit::Drop(NO_PLACE) };
        if sender != user {
            return Admit::Drop(WRONG_USER);
        }
        if &at.area != area {
            return Admit::Drop(WRONG_AREA);
        }
        Admit::Accept
    }
}
