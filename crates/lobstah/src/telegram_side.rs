//! The Telegram values of the card flows: callback data, the stored keyboard and the place of an ended card.

use lobstah_chat::cards::Side;
use lobstah_core::channel::button::Action;
use lobstah_core::channel::ids::{ActionId, AreaId, ChannelName, ThreadId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{InteractionRow, Target};
use lobstah_telegram::callback;
use lobstah_telegram::ids;
use lobstah_telegram::{Button, keyboard_json};

use crate::telegram_rows::{place, target};

static NAME: ChannelName = ids::CHANNEL;

pub(crate) struct Telegram;

impl Side for Telegram {
    fn name(&self) -> &ChannelName {
        &NAME
    }

    fn label(&self) -> &str {
        "telegram"
    }

    fn place(&self, at: &SurfaceRef) -> Option<(Option<AreaId>, Option<ThreadId>)> {
        let (chat_id, thread_id) = ids::ids_of(at)?;
        Some(place(chat_id, thread_id))
    }

    fn action(&self, action: Action, card_id: u64, index: u32) -> Option<ActionId> {
        ActionId::parse(&callback::encode(action, card_id, index)).ok()
    }

    fn read(&self, id: &ActionId) -> Option<(Action, u64, u32)> {
        callback::parse(id.as_str()).map(|c| (c.action, c.card_id, c.index))
    }

    fn keyboard(&self, buttons: &[(&str, &ActionId)]) -> String {
        let all: Vec<Button> = buttons
            .iter()
            .map(|(text, id)| Button { text: (*text).to_owned(), callback_data: id.as_str().to_owned() })
            .collect();
        keyboard_json(&all)
    }

    fn ended(&self, row: &InteractionRow) -> Option<(MessageRef, Target)> {
        let message = row.message.as_ref().and_then(ids::message_id)?;
        let chat_id = ids::chat_id_or_zero(row.area.as_ref())?;
        let thread_id = ids::thread_id_or_zero(row.thread.as_ref())?;
        let at = MessageRef { surface: ids::surface(chat_id, thread_id), id: ids::message(message) };
        Some((at, target(chat_id, thread_id)))
    }
}

#[cfg(test)]
mod tests {
    use lobstah_chat::cards::keyboard;

    use super::*;

    #[test]
    fn the_keyboard_keeps_its_callback_data_and_labels_byte_for_byte() {
        let text = keyboard(&Telegram, 12);
        assert!(text.contains("Allow once") && text.contains("Deny"));
        assert!(text.contains("p:12:1") && text.contains("p:12:0"));
        let parsed = lobstah_telegram::parse_keyboard(&text).unwrap();
        let buttons: Vec<(&str, &str)> =
            parsed.iter().flatten().map(|b| (b.text.as_str(), b.callback_data.as_str())).collect();
        assert_eq!(buttons, [("Allow once", "p:12:1"), ("Deny", "p:12:0")]);
    }

    #[test]
    fn an_ended_card_maps_to_its_message_and_place_and_a_bad_id_to_none() {
        let row = InteractionRow {
            id: 4,
            task_id: "t".to_owned(),
            session_id: "s".to_owned(),
            kind: "permission".to_owned(),
            state: "expired".to_owned(),
            answer: None,
            area: ids::area_opt(9),
            thread: ids::thread_opt(3),
            message: Some(ids::message(77)),
            cleared: false,
            expires_at: 1,
        };
        let (at, to) = Telegram.ended(&row).unwrap();
        assert_eq!((ids::ids_of(&at.surface), ids::message_id(&at.id)), (Some((9, 3)), Some(77)));
        assert_eq!(to, target(9, 3));
        let bad = InteractionRow { message: lobstah_core::channel::ids::MessageId::parse("x").ok(), ..row.clone() };
        assert!(Telegram.ended(&bad).is_none());
        let bad = InteractionRow { thread: lobstah_core::channel::ids::ThreadId::parse("abc").ok(), ..row };
        assert!(Telegram.ended(&bad).is_none());
    }

    #[test]
    fn an_id_this_channel_did_not_make_is_not_read() {
        let id = Telegram.action(Action::Perm, 12, 1).unwrap();
        assert_eq!(id.as_str(), "p:12:1");
        assert_eq!(Telegram.read(&id), Some((Action::Perm, 12, 1)));
        assert_eq!(Telegram.read(&ActionId::parse("Perm:12:1").unwrap()), None);
    }

    #[test]
    fn the_question_and_plan_keyboards_keep_their_callback_data_and_labels_byte_for_byte() {
        let options = vec![("Yes".to_owned(), "d".to_owned()), ("No".to_owned(), String::new())];
        let parsed = lobstah_telegram::parse_keyboard(&lobstah_chat::cards::question_keyboard(&Telegram, 12, &options));
        let buttons: Vec<(String, String)> =
            parsed.unwrap().iter().flatten().map(|b| (b.text.clone(), b.callback_data.clone())).collect();
        assert_eq!(buttons, [("Yes".to_owned(), "q:12:0".to_owned()), ("No".to_owned(), "q:12:1".to_owned())]);
        let parsed = lobstah_telegram::parse_keyboard(&lobstah_chat::cards::plan_keyboard(&Telegram, 12));
        let buttons: Vec<(String, String)> =
            parsed.unwrap().iter().flatten().map(|b| (b.text.clone(), b.callback_data.clone())).collect();
        let want = [("Approve plan", "p:12:0"), ("Tell Claude what to change", "p:12:1")];
        assert_eq!(buttons, want.map(|(a, b)| (a.to_owned(), b.to_owned())));
    }

    #[test]
    fn the_stored_options_match_what_serde_json_writes() {
        let odd = vec![
            ("a\"b\\c\u{1}\n".to_owned(), "é\t".to_owned()),
            (String::new(), "x".to_owned()),
            ("\r\u{8}\u{c}\u{1f}\u{7f}".to_owned(), "\u{1f}\r\u{8}\u{c}\u{7f}".to_owned()),
            ("say \"hi\" \\ ünï 日本 😀".to_owned(), "\"q\" \\ é 日本 \u{7f}".to_owned()),
        ];
        let list: Vec<serde_json::Value> =
            odd.iter().map(|(l, d)| serde_json::json!({"label": l, "description": d})).collect();
        assert_eq!(lobstah_chat::cards::options_json(&odd), serde_json::to_string(&list).unwrap());
    }

    #[test]
    fn the_run_and_reopen_keyboards_keep_their_callback_data_and_labels_byte_for_byte() {
        let commands = vec!["ls -la".to_owned(), "echo hi".to_owned()];
        let parsed = lobstah_telegram::parse_keyboard(&lobstah_chat::cards::run_keyboard(&Telegram, 4, &commands));
        let buttons: Vec<(String, String)> =
            parsed.unwrap().iter().flatten().map(|b| (b.text.clone(), b.callback_data.clone())).collect();
        assert_eq!(buttons, [("ls -la".to_owned(), "r:4:0".to_owned()), ("echo hi".to_owned(), "r:4:1".to_owned())]);
        let parsed = lobstah_telegram::parse_keyboard(&lobstah_chat::cards::reopen_keyboard(&Telegram, 4));
        let buttons: Vec<(&str, &str)> =
            parsed.iter().flatten().flatten().map(|b| (b.text.as_str(), b.callback_data.as_str())).collect();
        assert_eq!(buttons, [("Reopen & Continue", "r:4:0"), ("Cancel", "r:4:1")]);
    }

    #[test]
    fn the_stored_commands_match_what_serde_json_writes_and_reads() {
        let odd = vec![
            "a\"b\\c\u{1}\n".to_owned(),
            String::new(),
            "\r\u{8}\u{c}\u{1f}\u{7f}".to_owned(),
            "say \"hi\" \\ ünï 日本 😀".to_owned(),
        ];
        let text = lobstah_chat::cards::commands_json(&odd);
        assert_eq!(text, serde_json::to_string(&odd).unwrap());
        assert_eq!(lobstah_chat::cards::commands_of(&serde_json::to_string(&odd).unwrap()), odd);
        assert_eq!(lobstah_chat::cards::commands_of("not json"), Vec::<String>::new());
    }
}
