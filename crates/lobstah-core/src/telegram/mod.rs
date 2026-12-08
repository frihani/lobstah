//! The pure Telegram rules, with no network and no storage (`no_std`).
//!
//! 1. The sender allowlist for updates (SPEC 46): only ids and the update kind are read, never a text or a name.
//! 2. Outgoing text: `Outgoing` redacts on construction, and `split` cuts it by UTF-16 units (SPEC 81.4).
//! 3. Topic titles: `Title` redacts, adds the tick or wastebasket prefix and fits the name limit (SPEC 28).
//! 4. Routing: `route_update` maps an accepted message to a new task, task input, the unsupported reply or nothing.
//! 5. Failure classes: `classify_failure` maps a Bot API failure to retry, gone topic, done, drop or stop.

pub mod callback;
mod command;
pub mod display;
mod errors;
pub mod handover;
pub mod icon;
mod keys;
pub mod menu;
pub mod nudge;
mod outgoing;
pub mod permission;
pub mod photo;
pub mod plan;
pub mod question;
pub mod questions;
mod route;
mod title;
pub mod typing;

pub use command::{Command, Name, parse_command, passes_to_claude};
pub use errors::{Class, Failure, TOPIC_GONE_TEXTS, classify_failure};
pub use keys::{error_key, loose_reply_key, reply_key};
pub use outgoing::{MESSAGE_UNITS, Outgoing, split, utf16_len};
pub use route::{Content, MessageFacts, Routed, route_update};
pub use title::{DELETED_PREFIX, DONE_PREFIX, Phase, TITLE_UNITS, Title};

/// The kind of one update. Anything the bot does not use is `Other`, a channel post included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Message,
    EditedMessage,
    CallbackQuery,
    Other,
}

/// What the classifier reads from one update. For a callback query `chat_id` is the chat of its message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateFacts {
    pub update_id: i64,
    pub kind: Kind,
    pub sender_id: Option<i64>,
    pub sender_is_bot: bool,
    pub chat_id: Option<i64>,
}

/// Why an update is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    NotConfigured,
    Kind,
    NoSender,
    BotSender,
    NoChat,
    WrongUser,
    WrongChat,
}

impl DropReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotConfigured => "user_id or chat_id is not set",
            Self::Kind => "kind not handled",
            Self::NoSender => "no sender",
            Self::BotSender => "bot sender",
            Self::NoChat => "no chat",
            Self::WrongUser => "sender not allowed",
            Self::WrongChat => "chat not allowed",
        }
    }
}

/// The verdict for one update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Accept,
    Drop(DropReason),
}

/// Both the sender and the chat must equal the configured ids. A zero id in the config accepts nothing.
pub const fn classify(f: &UpdateFacts, allowed_user: i64, allowed_chat: i64) -> Verdict {
    if allowed_user == 0 || allowed_chat == 0 {
        return Verdict::Drop(DropReason::NotConfigured);
    }
    if !matches!(f.kind, Kind::Message | Kind::CallbackQuery) {
        return Verdict::Drop(DropReason::Kind);
    }
    let Some(sender) = f.sender_id else { return Verdict::Drop(DropReason::NoSender) };
    if f.sender_is_bot {
        return Verdict::Drop(DropReason::BotSender);
    }
    let Some(chat) = f.chat_id else { return Verdict::Drop(DropReason::NoChat) };
    if sender != allowed_user {
        return Verdict::Drop(DropReason::WrongUser);
    }
    if chat != allowed_chat {
        return Verdict::Drop(DropReason::WrongChat);
    }
    Verdict::Accept
}

#[cfg(test)]
mod tests {
    use super::*;

    const U: i64 = 11;
    const C: i64 = 22;

    fn facts(kind: Kind, sender: Option<i64>, bot: bool, chat: Option<i64>) -> UpdateFacts {
        UpdateFacts { update_id: 1, kind, sender_id: sender, sender_is_bot: bot, chat_id: chat }
    }

    #[test]
    fn the_table() {
        use DropReason as R;
        use Kind as K;
        let cases = [
            (facts(K::Message, Some(U), false, Some(C)), U, C, Verdict::Accept),
            (facts(K::CallbackQuery, Some(U), false, Some(C)), U, C, Verdict::Accept),
            (facts(K::Message, Some(U), false, Some(C)), 0, C, Verdict::Drop(R::NotConfigured)),
            (facts(K::Message, Some(U), false, Some(C)), U, 0, Verdict::Drop(R::NotConfigured)),
            (facts(K::Message, Some(0), false, Some(0)), 0, 0, Verdict::Drop(R::NotConfigured)),
            (facts(K::EditedMessage, Some(U), false, Some(C)), U, C, Verdict::Drop(R::Kind)),
            (facts(K::Other, Some(U), false, Some(C)), U, C, Verdict::Drop(R::Kind)),
            (facts(K::Message, None, false, Some(C)), U, C, Verdict::Drop(R::NoSender)),
            (facts(K::Message, Some(U), true, Some(C)), U, C, Verdict::Drop(R::BotSender)),
            (facts(K::Message, Some(U), false, None), U, C, Verdict::Drop(R::NoChat)),
            (facts(K::CallbackQuery, Some(U), false, None), U, C, Verdict::Drop(R::NoChat)),
            (facts(K::Message, Some(12), false, Some(C)), U, C, Verdict::Drop(R::WrongUser)),
            (facts(K::Message, Some(U), false, Some(23)), U, C, Verdict::Drop(R::WrongChat)),
            (facts(K::CallbackQuery, Some(12), false, Some(C)), U, C, Verdict::Drop(R::WrongUser)),
            (facts(K::CallbackQuery, Some(U), false, Some(23)), U, C, Verdict::Drop(R::WrongChat)),
            (facts(K::Message, Some(U), false, Some(-1_001_234)), U, -1_001_234, Verdict::Accept),
            (facts(K::Message, Some(U), false, Some(-1_001_234)), U, -1_001_235, Verdict::Drop(R::WrongChat)),
            (facts(K::Message, Some(U), false, Some(-1_001_234)), U, C, Verdict::Drop(R::WrongChat)),
            (facts(K::Message, Some(U), false, Some(U)), U, C, Verdict::Drop(R::WrongChat)),
        ];
        for (f, u, c, want) in cases {
            assert_eq!(classify(&f, u, c), want, "{f:?} {u} {c}");
        }
    }

    #[test]
    fn a_reason_has_text() {
        assert_eq!(DropReason::WrongUser.as_str(), "sender not allowed");
    }
}
