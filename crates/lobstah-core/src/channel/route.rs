//! Routing of one accepted update (SPEC 19, 22, 28). Pure: it reads kinds and ids, never a text.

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

/// What the handler does with an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Routed {
    NewTask,
    TaskInput { thread_id: i64 },
    Unsupported { thread_id: Option<i64> },
    Ignore,
}

/// A text in General makes a task, a text in a topic is input for its task, other content gets the fixed reply.
#[must_use]
pub const fn route_update(f: &MessageFacts) -> Routed {
    match (f.kind, f.content, f.thread_id) {
        (Kind::Message, Content::Text, None) => Routed::NewTask,
        (Kind::Message, Content::Text, Some(thread_id)) => Routed::TaskInput { thread_id },
        (Kind::Message, Content::Unsupported, thread_id) => Routed::Unsupported { thread_id },
        _ => Routed::Ignore,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn f(kind: Kind, content: Content, thread_id: Option<i64>) -> MessageFacts {
        MessageFacts { kind, content, thread_id }
    }

    #[test]
    fn the_table() {
        use Content as C;
        use Kind as K;
        use Routed as R;
        let cases = [
            (f(K::Message, C::Text, None), R::NewTask),
            (f(K::Message, C::Text, Some(7)), R::TaskInput { thread_id: 7 }),
            (f(K::Message, C::Unsupported, None), R::Unsupported { thread_id: None }),
            (f(K::Message, C::Unsupported, Some(7)), R::Unsupported { thread_id: Some(7) }),
            (f(K::Message, C::Service, None), R::Ignore),
            (f(K::Message, C::Service, Some(7)), R::Ignore),
            (f(K::CallbackQuery, C::Text, Some(7)), R::Ignore),
            (f(K::EditedMessage, C::Text, None), R::Ignore),
            (f(K::Other, C::Unsupported, None), R::Ignore),
        ];
        for (facts, want) in cases {
            assert_eq!(route_update(&facts), want, "{facts:?}");
        }
    }
}
