//! The kinds and facts of one inbound update (SPEC 19, 22, 28). Pure: it reads kinds and ids, never a text.

/// The kind of one update. Anything the bot does not use is `Other`, a channel post included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Message,
    EditedMessage,
    CallbackQuery,
    Other,
}

/// What a message holds. A caption, a photo, a document, a sticker or a voice note is `Unsupported`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    Text,
    Unsupported,
    /// A forum topic event, a pin, a new member and the like.
    Service,
}

/// What the router reads. `thread_id` is `None` for the General topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageFacts {
    pub kind: Kind,
    pub content: Content,
    pub thread_id: Option<i64>,
}
