//! The tool side of the poll loop: the cursor in the database and the allowlist in front of the handler.
//!
//! An update from a sender that is not allowed never reaches `Handler`. `admit` is the one place that decides.

use std::sync::Arc;

use lobstah_chat::inbound::{Admit, CursorFault, CursorStore, EventHandler};
use lobstah_database::SqliteStore;
use lobstah_delivery::InEvent;
use lobstah_tasks::ChannelState;
use lobstah_telegram::allow::{Verdict, classify};
use lobstah_telegram::{Stash, ids};

use crate::telegram_handler::Handler;

/// The configured ids. A zero accepts nothing.
#[derive(Clone, Copy, Debug)]
pub struct Allowed {
    pub user_id: i64,
    pub chat_id: i64,
}

/// The cursor of the Telegram channel, in the database.
pub struct DbCursor(pub SqliteStore);

impl CursorStore for DbCursor {
    fn load(&self) -> Result<Option<String>, CursorFault> {
        let saved = self.0.cursor(&ids::CHANNEL).map_err(|_| CursorFault)?;
        // Text that is not a number is an error, never "none saved".
        match saved {
            Some(text) if ids::offset(&text).is_none() => Err(CursorFault),
            other => Ok(other),
        }
    }

    fn save(&self, next: &str) -> Result<(), CursorFault> {
        self.0.set_cursor(&ids::CHANNEL, next).map_err(|_| CursorFault)
    }
}

/// The allowlist and the handler. The handler still reads the full update, which the stash keeps for one batch.
pub struct Intake {
    pub handler: Handler,
    pub stash: Arc<Stash>,
    pub allowed: Allowed,
}

/// The allowlist step. An update that is not in the stash is dropped: the allowlist cannot decide without its facts.
fn decide(stash: &Stash, allowed: Allowed, event: &InEvent) -> Admit {
    let Some(update) = stash.find(&event.key) else { return Admit::Drop("update not found") };
    match classify(&update.facts, allowed.user_id, allowed.chat_id) {
        Verdict::Accept => Admit::Accept,
        Verdict::Drop(why) => Admit::Drop(why.as_str()),
    }
}

impl EventHandler for Intake {
    fn admit(&self, event: &InEvent) -> Admit {
        decide(&self.stash, self.allowed, event)
    }

    fn handle(&self, event: &InEvent) {
        let Some(update) = self.stash.find(&event.key) else { return };
        self.handler.accepted(update.facts.update_id);
        self.handler.incoming(&update);
    }
}

#[cfg(test)]
mod tests {
    use lobstah_delivery::InKind;
    use serde_json::json;

    use super::*;

    const ALLOWED: Allowed = Allowed { user_id: 11, chat_id: 22 };

    fn service(id: i64, sender: i64) -> serde_json::Value {
        json!({"update_id": id, "message": {"message_id": 1, "chat": {"id": 22}, "from": {"id": sender}, "pinned_message": {}}})
    }

    fn event(key: &str) -> InEvent {
        InEvent { key: key.to_owned(), from: None, bot: false, surface: None, kind: InKind::Ignored, after: None }
    }

    fn stash_of(updates: &[serde_json::Value]) -> Stash {
        let stash = Stash::default();
        stash.set(updates.iter().filter_map(lobstah_telegram::incoming).collect());
        stash
    }

    #[test]
    fn admit_drops_an_unknown_or_foreign_update_and_accepts_the_allowed_sender() {
        let text = |id: i64, sender: i64| json!({"update_id": id, "message": {"message_id": 1, "chat": {"id": 22}, "from": {"id": sender}, "text": "x"}});
        let stash = stash_of(&[text(1, 11), text(2, 99), service(3, 11), service(4, 99)]);
        let got = |key: &str| decide(&stash, ALLOWED, &event(key));
        assert_eq!(got("9"), Admit::Drop("update not found"));
        assert_eq!(got("2"), Admit::Drop("sender not allowed"));
        assert_eq!(got("1"), Admit::Accept);
        assert_eq!(got("3"), Admit::Accept);
        assert_eq!(got("4"), Admit::Drop("sender not allowed"));
        assert_eq!(
            decide(&stash, Allowed { user_id: 0, chat_id: 22 }, &event("1")),
            Admit::Drop("user_id or chat_id is not set")
        );
    }
}
