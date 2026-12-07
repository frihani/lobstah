//! The update envelope. Only the ids the allowlist needs are kept. The text of a message is never read or held.

use lobstah_core::telegram::{Kind, UpdateFacts};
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
}
