//! The update envelope. `facts` keeps only the ids the allowlist needs. `incoming` adds the content kind, the topic and
//! the text of a text message. The allowlist runs on `facts` before anything reads an `Incoming`.

use lobstah_core::channel::route::{Content, Kind, MessageFacts};

use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
struct User {
    id: i64,
    #[serde(default)]
    is_bot: bool,
}

#[derive(Deserialize)]
struct Chat {
    id: i64,
}

#[derive(Deserialize)]
struct Message {
    from: Option<User>,
    chat: Option<Chat>,
}

#[derive(Deserialize)]
struct Callback {
    from: Option<User>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Raw {
    message: Option<Message>,
    edited_message: Option<Message>,
    callback_query: Option<Callback>,
}

fn of_message(update_id: i64, kind: Kind, m: &Message) -> UpdateFacts {
    UpdateFacts {
        update_id,
        kind,
        sender_id: m.from.as_ref().map(|u| u.id),
        sender_is_bot: m.from.as_ref().is_some_and(|u| u.is_bot),
        chat_id: m.chat.as_ref().map(|c| c.id),
    }
}

fn other(update_id: i64) -> UpdateFacts {
    UpdateFacts { update_id, kind: Kind::Other, sender_id: None, sender_is_bot: false, chat_id: None }
}

/// The facts of one update, or `None` when it has no numeric `update_id`. A shape that does not parse is kind `Other`.
pub fn facts(value: &Value) -> Option<UpdateFacts> {
    let id = value.get("update_id")?.as_i64()?;
    let Ok(raw) = Raw::deserialize(value) else { return Some(other(id)) };
    Some(match raw {
        Raw { message: Some(m), .. } => of_message(id, Kind::Message, &m),
        Raw { callback_query: Some(c), .. } => UpdateFacts {
            update_id: id,
            kind: Kind::CallbackQuery,
            sender_id: c.from.as_ref().map(|u| u.id),
            sender_is_bot: c.from.as_ref().is_some_and(|u| u.is_bot),
            chat_id: c.message.and_then(|m| m.chat).map(|c| c.id),
        },
        Raw { edited_message: Some(m), .. } => of_message(id, Kind::EditedMessage, &m),
        Raw { .. } => other(id),
    })
}

/// Keys of a service message. Such a message is dropped quietly.
const SERVICE_KEYS: [&str; 17] = [
    "forum_topic_created",
    "forum_topic_edited",
    "forum_topic_closed",
    "forum_topic_reopened",
    "general_forum_topic_hidden",
    "general_forum_topic_unhidden",
    "pinned_message",
    "new_chat_members",
    "left_chat_member",
    "new_chat_title",
    "new_chat_photo",
    "delete_chat_photo",
    "group_chat_created",
    "supergroup_chat_created",
    "message_auto_delete_timer_changed",
    "migrate_to_chat_id",
    "migrate_from_chat_id",
];

/// The topic id of the General topic in a forum chat.
const GENERAL_THREAD: i64 = 1;

/// What the allowlist reads from one update. For a callback query `chat_id` is the chat of its message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateFacts {
    pub update_id: i64,
    pub kind: Kind,
    pub sender_id: Option<i64>,
    pub sender_is_bot: bool,
    pub chat_id: Option<i64>,
}

/// One update with what the router and the use cases need. The text is held only for a `Content::Text` message.
/// `Debug` shows no text.
#[derive(Clone, PartialEq, Eq)]
pub struct Incoming {
    pub facts: UpdateFacts,
    pub message: MessageFacts,
    text: Option<String>,
    callback: Option<CallbackFacts>,
}

/// What a button tap carries. `data` is kept only when it fits the Bot API bound of 64 bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct CallbackFacts {
    pub query_id: String,
    pub data: Option<String>,
    pub chat_id: i64,
    pub message_id: i64,
    /// The topic of the message. `None` for General.
    pub thread_id: Option<i64>,
}

impl Incoming {
    /// The text of the message. It goes only to the task use cases, never to a log, an error or the outbox.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// The tap, for a callback query that names a message.
    #[must_use]
    pub const fn callback(&self) -> Option<&CallbackFacts> {
        self.callback.as_ref()
    }
}

impl std::fmt::Debug for Incoming {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Incoming({:?}, {:?}, text {}, callback {})",
            self.facts,
            self.message,
            self.text.is_some(),
            self.callback.is_some()
        )
    }
}

/// The topic of a message. General is told apart as the Bot API gives it: a message is in a topic only when
/// `is_topic_message` is true and `message_thread_id` is not 1. A reply in General carries a thread id but no flag.
fn thread_of(m: &serde_json::Map<String, Value>) -> Option<i64> {
    let in_topic = m.get("is_topic_message").and_then(Value::as_bool) == Some(true);
    let id = m.get("message_thread_id").and_then(Value::as_i64)?;
    (in_topic && id != GENERAL_THREAD).then_some(id)
}

/// The facts of one update plus its content and topic, or `None` when it has no numeric `update_id`.
pub fn incoming(value: &Value) -> Option<Incoming> {
    let facts = facts(value)?;
    let m = value.get("message").and_then(Value::as_object).filter(|_| facts.kind == Kind::Message);
    let (content, thread_id, text) = match m {
        None => (Content::Unsupported, None, None),
        Some(m) if SERVICE_KEYS.iter().any(|k| m.contains_key(*k)) => (Content::Service, thread_of(m), None),
        Some(m) => match m.get("text").and_then(Value::as_str) {
            Some(t) => (Content::Text, thread_of(m), Some(t.to_owned())),
            None => (Content::Unsupported, thread_of(m), None),
        },
    };
    let callback = callback_of(value, facts.kind);
    Some(Incoming { facts, message: MessageFacts { kind: facts.kind, content, thread_id }, text, callback })
}

/// The longest callback data the Bot API sends.
const DATA_MAX: usize = crate::callback::DATA_MAX;

fn callback_of(value: &Value, kind: Kind) -> Option<CallbackFacts> {
    if kind != Kind::CallbackQuery {
        return None;
    }
    let q = value.get("callback_query")?.as_object()?;
    let m = q.get("message")?.as_object()?;
    Some(CallbackFacts {
        query_id: q.get("id")?.as_str()?.to_owned(),
        data: q.get("data").and_then(Value::as_str).filter(|d| d.len() <= DATA_MAX).map(str::to_owned),
        chat_id: m.get("chat")?.get("id")?.as_i64()?,
        message_id: m.get("message_id")?.as_i64()?,
        thread_id: thread_of(m),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_callback_keeps_the_query_data_and_message_ids() {
        let m = json!({"message_id": 90, "message_thread_id": 7, "is_topic_message": true, "chat": {"id": 22}});
        let v =
            json!({"update_id": 6, "callback_query": {"id": "q1", "data": "r:1:0", "from": {"id": 11}, "message": m}});
        let c = incoming(&v).unwrap();
        let cb = c.callback().unwrap();
        assert_eq!(
            (cb.query_id.as_str(), cb.data.as_deref(), cb.chat_id, cb.message_id, cb.thread_id),
            ("q1", Some("r:1:0"), 22, 90, Some(7))
        );
        assert!(c.text().is_none());
    }

    #[test]
    fn long_data_a_missing_message_and_a_plain_message_give_no_usable_tap() {
        let m = json!({"message_id": 90, "chat": {"id": 22}});
        let long = json!({"update_id": 1, "callback_query": {"id": "q", "data": "x".repeat(65), "from": {"id": 11}, "message": m}});
        assert_eq!(incoming(&long).unwrap().callback().unwrap().data, None);
        let none = json!({"update_id": 2, "callback_query": {"id": "q", "data": "r:1:0", "from": {"id": 11}}});
        assert!(incoming(&none).unwrap().callback().is_none());
        let text = json!({"update_id": 3, "message": {"text": "x", "from": {"id": 11}, "chat": {"id": 22}}});
        assert!(incoming(&text).unwrap().callback().is_none());
    }

    #[test]
    fn a_message_keeps_ids_only() {
        let v = json!({"update_id": 5, "message": {"text": "secret", "from": {"id": 11, "is_bot": false, "first_name": "x"}, "chat": {"id": 22, "title": "t"}}});
        let f = facts(&v).unwrap();
        assert_eq!(
            (f.update_id, f.kind, f.sender_id, f.chat_id, f.sender_is_bot),
            (5, Kind::Message, Some(11), Some(22), false)
        );
        assert!(!format!("{f:?}").contains("secret"));
    }

    #[test]
    fn a_callback_takes_the_chat_of_its_message() {
        let v = json!({"update_id": 6, "callback_query": {"from": {"id": 11}, "message": {"chat": {"id": 22}}}});
        let f = facts(&v).unwrap();
        assert_eq!((f.kind, f.sender_id, f.chat_id), (Kind::CallbackQuery, Some(11), Some(22)));
        let none = json!({"update_id": 7, "callback_query": {"from": {"id": 11}}});
        assert_eq!(facts(&none).unwrap().chat_id, None);
    }

    #[test]
    fn edited_channel_and_odd_updates() {
        let edited = json!({"update_id": 8, "edited_message": {"from": {"id": 11}, "chat": {"id": 22}}});
        assert_eq!(facts(&edited).unwrap().kind, Kind::EditedMessage);
        assert_eq!(facts(&json!({"update_id": 9, "channel_post": {"chat": {"id": 22}}})).unwrap().kind, Kind::Other);
        assert_eq!(facts(&json!({"update_id": 10, "message": 5})).unwrap().kind, Kind::Other);
        assert!(facts(&json!({"message": {}})).is_none());
        assert!(facts(&json!({"update_id": "x"})).is_none());
    }

    #[test]
    fn sender_chat_and_forward_origin_are_ignored() {
        let plain = json!({"update_id": 1, "message": {"from": {"id": 11}, "chat": {"id": 22}}});
        let sc =
            json!({"update_id": 1, "message": {"from": {"id": 11}, "chat": {"id": 22}, "sender_chat": {"id": 99}}});
        let fwd = json!({"update_id": 1, "message": {"from": {"id": 11}, "chat": {"id": 22},
            "forward_origin": {"type": "user", "sender_user": {"id": 99}}}});
        assert_eq!(facts(&sc), facts(&plain));
        assert_eq!(facts(&fwd), facts(&plain));
    }

    #[test]
    fn a_sender_id_that_is_not_an_i64_makes_the_update_other() {
        for (n, id) in [("1.5", "1.5"), ("string", "\"11\""), ("over", "9223372036854775808")] {
            let text = format!(r#"{{"update_id": 7, "message": {{"from": {{"id": {id}}}, "chat": {{"id": 22}}}}}}"#);
            let f = facts(&serde_json::from_str(&text).unwrap()).unwrap();
            assert_eq!((f.update_id, f.kind, f.sender_id, f.chat_id), (7, Kind::Other, None, None), "{n}");
        }
    }

    #[test]
    fn a_bot_sender_is_marked() {
        let v = json!({"update_id": 1, "message": {"from": {"id": 11, "is_bot": true}, "chat": {"id": 22}}});
        assert!(facts(&v).unwrap().sender_is_bot);
    }

    fn inc(m: &Value) -> Incoming {
        incoming(&json!({"update_id": 1, "message": m})).unwrap()
    }

    fn base(extra: &Value) -> Value {
        let mut m = json!({"from": {"id": 11}, "chat": {"id": 22}}); // no-mut: the extra keys are added below
        for (k, v) in extra.as_object().unwrap() {
            m[k] = v.clone();
        }
        m
    }

    #[test]
    fn text_thread_and_general() {
        let general = inc(&base(&json!({"text": "hi"})));
        assert_eq!(
            (general.message.content, general.message.thread_id, general.text()),
            (Content::Text, None, Some("hi"))
        );
        let topic = inc(&base(&json!({"text": "hi", "message_thread_id": 7, "is_topic_message": true})));
        assert_eq!((topic.message.content, topic.message.thread_id), (Content::Text, Some(7)));
        let one = inc(&base(&json!({"text": "hi", "message_thread_id": 1, "is_topic_message": true})));
        assert_eq!(one.message.thread_id, None);
        let reply_in_general = inc(&base(&json!({"text": "hi", "message_thread_id": 55})));
        assert_eq!(reply_in_general.message.thread_id, None);
    }

    #[test]
    fn unsupported_kinds_have_no_text() {
        for extra in [
            json!({"caption": "c", "photo": [{"file_id": "x"}]}),
            json!({"document": {"file_id": "x"}}),
            json!({"sticker": {"file_id": "x"}}),
            json!({"voice": {"file_id": "x"}}),
            json!({}),
        ] {
            let i = inc(&base(&extra));
            assert_eq!((i.message.content, i.text()), (Content::Unsupported, None));
        }
    }

    #[test]
    fn service_messages_are_service() {
        for key in SERVICE_KEYS {
            let i = inc(&base(&json!({ key: {"name": "t"}, "message_thread_id": 7, "is_topic_message": true})));
            assert_eq!((i.message.content, i.text()), (Content::Service, None), "{key}");
        }
    }

    #[test]
    fn a_long_text_and_emoji_are_kept_whole() {
        let long = "x".repeat(4096);
        assert_eq!(inc(&base(&json!({"text": long}))).text().map(str::len), Some(4096));
        let emoji = "\u{1f99e} caf\u{e9}";
        assert_eq!(inc(&base(&json!({"text": emoji}))).text(), Some(emoji));
    }

    #[test]
    fn debug_shows_no_text() {
        let i = inc(&base(&json!({"text": "SECRET"})));
        assert!(!format!("{i:?}").contains("SECRET"));
        let c =
            incoming(&json!({"update_id": 2, "callback_query": {"from": {"id": 11}, "message": {"chat": {"id": 22}}}}));
        assert_eq!(c.unwrap().message.content, Content::Unsupported);
    }
}
