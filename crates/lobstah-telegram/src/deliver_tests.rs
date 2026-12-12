//! The delivery contract over a fake wire: the right Bot API method and fields go out, the result maps back.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::{Outgoing, Phase, Title};
use lobstah_delivery::{
    ActionId, Button, Card, Channel, CommandSpec, DeliveryError, FileRef, IconSet, MessageRef, Outbound, SurfaceRef,
    Urgency,
};
use serde_json::{Value, json};

use crate::client::{BotClient, BotTransport};
use crate::deliver::TelegramChannel;
use crate::envelope::Envelope;
use crate::error::TelegramError;
use crate::ids;

pub(crate) type Reply = Result<Envelope, TelegramError>;
const CHAT: i64 = -1_001_234;

pub(crate) fn ok(result: &Value) -> Envelope {
    Envelope { ok: true, result: Some(result.clone()), error_code: None, description: None, retry_after: None }
}

pub(crate) fn fail(code: i64, description: &str, retry_after: Option<u64>) -> Envelope {
    let (error_code, description) = (Some(code), Some(description.to_owned()));
    Envelope { ok: false, result: None, error_code, description, retry_after }
}

/// A thread-safe fake wire. A scripted reply answers the first call of its method, then the defaults apply.
#[derive(Default)]
pub(crate) struct Fake {
    pub calls: Mutex<Vec<(String, Value, Duration)>>,
    pub script: Mutex<VecDeque<(String, Reply)>>,
}

impl Fake {
    pub fn then(&self, method: &str, r: Envelope) {
        self.then_reply(method, Ok(r));
    }

    pub fn then_reply(&self, method: &str, r: Reply) {
        self.script.lock().unwrap().push_back((method.to_owned(), r));
    }

    pub fn methods(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|c| c.0.clone()).collect()
    }

    pub fn call_at(&self, i: usize) -> (String, Value, Duration) {
        self.calls.lock().unwrap()[i].clone()
    }
}

impl BotTransport for Fake {
    fn call(&self, method: &str, body: &Value, timeout: Duration) -> Reply {
        self.calls.lock().unwrap().push((method.to_owned(), body.clone(), timeout));
        let at = self.script.lock().unwrap().iter().position(|(m, _)| m == method);
        if let Some((_, r)) = at.and_then(|i| self.script.lock().unwrap().remove(i)) {
            return r;
        }
        Ok(default_reply(method))
    }

    fn upload(&self, method: &str, content_type: &str, body: &[u8], timeout: Duration) -> Reply {
        let text = format!("{content_type}|{}", String::from_utf8_lossy(body));
        self.calls.lock().unwrap().push((method.to_owned(), json!(text), timeout));
        Ok(ok(&json!({"message_id": 8})))
    }
}

fn default_reply(method: &str) -> Envelope {
    match method {
        "createForumTopic" => ok(&json!({"message_thread_id": 9})),
        "sendMessage" => ok(&json!({"message_id": 5})),
        "getMe" => ok(&json!({"id": 77, "username": "lobstah_bot"})),
        "getForumTopicIconStickers" => ok(&json!([{"emoji": "\u{26A1}\u{FE0F}", "custom_emoji_id": "E1"}])),
        _ => ok(&json!(true)),
    }
}

fn chan() -> (TelegramChannel<Arc<Fake>>, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    (TelegramChannel::new(BotClient::new(Arc::clone(&fake)), CHAT), fake)
}

fn title() -> Title {
    Title::new("Fix the build", Phase::Active)
}

fn text(s: &str) -> Outgoing {
    Outgoing::new(s)
}

fn surface() -> SurfaceRef {
    ids::surface(CHAT, 9)
}

fn at() -> MessageRef {
    MessageRef { surface: surface(), id: ids::message(5) }
}

fn plain(s: &str) -> Outbound {
    Outbound { text: text(s), card: None, alert: true }
}

#[test]
fn the_name_and_limits_are_the_telegram_numbers() {
    let (c, _) = chan();
    let l = c.limits();
    assert_eq!(c.name(), ids::CHANNEL);
    assert_eq!((l.max_text, l.max_title, l.max_caption, l.max_action_id), (4096, 128, 1024, 64));
    assert_eq!(l.max_file_bytes, 10_485_760);
    assert!(l.typing && l.state_icon && l.command_menu && l.files_out && !l.edit && !l.files_in);
}

#[test]
fn open_surface_creates_a_topic_sets_the_icon_and_returns_text_ids() {
    let (c, f) = chan();
    let got = c.open_surface(&title(), Icon::Working).unwrap();
    assert_eq!((got.area.as_str(), got.thread.as_str(), got.channel.as_str()), ("-1001234", "9", "telegram"));
    assert_eq!(f.methods(), ["createForumTopic", "getForumTopicIconStickers", "editForumTopic"]);
    assert_eq!(f.call_at(0).1, json!({"chat_id": CHAT, "name": title().as_str()}));
    assert_eq!(f.call_at(2).1, json!({"chat_id": CHAT, "message_thread_id": 9, "icon_custom_emoji_id": "E1"}));
}

#[test]
fn the_icon_list_is_fetched_once_and_a_failed_icon_does_not_fail_the_open() {
    let (c, f) = chan();
    c.open_surface(&title(), Icon::Working).unwrap();
    c.set_state(&surface(), &title(), Icon::Working).unwrap();
    let n = f.methods().iter().filter(|m| *m == "getForumTopicIconStickers").count();
    assert_eq!(n, 1);
    let (c, f) = chan();
    f.then("getForumTopicIconStickers", fail(500, "x", None));
    assert!(c.open_surface(&title(), Icon::Working).is_ok());
}

#[test]
fn send_posts_text_with_a_keyboard_and_the_alert_flag() {
    let (c, f) = chan();
    let card = Card { rows: vec![vec![Button { label: text("Yes"), action: ActionId::parse("r:1:0").unwrap() }]] };
    let msg = Outbound { text: text("Run? ls"), card: Some(card), alert: false };
    let got = c.send(&surface(), &msg).unwrap();
    assert_eq!((got.id.as_str(), got.surface), ("5", surface()));
    let (m, body, _) = f.call_at(0);
    assert_eq!(m, "sendMessage");
    assert_eq!(body["chat_id"], CHAT);
    assert_eq!(body["message_thread_id"], 9);
    assert_eq!(body["disable_notification"], true);
    assert_eq!(body["reply_markup"], json!({"inline_keyboard": [[{"text": "Yes", "callback_data": "r:1:0"}]]}));
    c.send(&ids::surface(CHAT, 0), &plain("hi")).unwrap();
    let (_, body, _) = f.call_at(1);
    assert!(body.get("message_thread_id").is_none() && body.get("reply_markup").is_none());
    assert_eq!(body["disable_notification"], false);
}

#[test]
fn edit_and_fetch_file_are_refused_because_no_call_exists() {
    let (c, f) = chan();
    assert!(matches!(c.edit(&at(), &plain("x")), Err(DeliveryError::Rejected(_))));
    let file = FileRef { id: "f".into(), name: "a".into(), size: 1 };
    assert!(matches!(c.fetch_file(&file, 10), Err(DeliveryError::Rejected(_))));
    assert!(f.methods().is_empty());
}

#[test]
fn clear_buttons_uses_the_normal_or_the_quick_deadline() {
    let (c, f) = chan();
    c.clear_buttons(&at(), Urgency::Normal).unwrap();
    c.clear_buttons(&at(), Urgency::Quick).unwrap();
    let (m, body, slow) = f.call_at(0);
    let (m2, _, quick) = f.call_at(1);
    assert_eq!((m.as_str(), m2.as_str()), ("editMessageReplyMarkup", "editMessageReplyMarkup"));
    assert_eq!(body, json!({"chat_id": CHAT, "message_id": 5, "reply_markup": {"inline_keyboard": []}}));
    assert_eq!((slow, quick), (Duration::from_secs(30), Duration::from_secs(5)));
}

#[test]
fn set_state_retitles_then_sets_the_icon_and_the_default_icon_clears_it() {
    let (c, f) = chan();
    c.set_state(&surface(), &title(), Icon::Default).unwrap();
    assert_eq!(f.methods(), ["editForumTopic", "editForumTopic"]);
    assert_eq!(f.call_at(0).1, json!({"chat_id": CHAT, "message_thread_id": 9, "name": title().as_str()}));
    assert_eq!(f.call_at(1).1["icon_custom_emoji_id"], "");
}

#[test]
fn an_unchanged_title_does_not_stop_set_state_and_an_unchanged_close_is_reported() {
    let (c, f) = chan();
    f.then("editForumTopic", fail(400, "Bad Request: TOPIC_NOT_MODIFIED", None));
    c.set_state(&surface(), &title(), Icon::Default).unwrap();
    assert_eq!(f.methods(), ["editForumTopic", "editForumTopic"]);
    f.then("closeForumTopic", fail(400, "Bad Request: TOPIC_NOT_MODIFIED", None));
    assert_eq!(c.close(&surface()), Err(DeliveryError::Unchanged));
}

#[test]
fn reopen_makes_one_call_and_leaves_the_title() {
    let (c, f) = chan();
    c.reopen(&surface()).unwrap();
    assert_eq!(f.methods(), ["reopenForumTopic"]);
    assert_eq!(f.call_at(0).1, json!({"chat_id": CHAT, "message_thread_id": 9}));
}

#[test]
fn a_method_with_a_surface_sends_every_call_to_the_chat_of_that_surface() {
    let other = ids::surface(-5, 9);
    let (c, f) = chan();
    c.set_state(&other, &title(), Icon::Default).unwrap();
    c.close(&other).unwrap();
    c.reopen(&other).unwrap();
    let n = f.methods().len();
    let chats: Vec<Value> = (0..n).map(|i| f.call_at(i).1["chat_id"].clone()).collect();
    assert_eq!(chats.iter().filter(|v| !v.is_null()).count(), 4);
    assert!(chats.iter().all(|v| v.is_null() || *v == json!(-5)));
}

#[test]
fn typing_sends_the_chat_action() {
    let (c, f) = chan();
    c.typing(&surface()).unwrap();
    assert_eq!(f.call_at(0).1, json!({"chat_id": CHAT, "action": "typing", "message_thread_id": 9}));
    assert_eq!(f.call_at(0).0, "sendChatAction");
}

#[test]
fn sync_commands_writes_every_scope() {
    let (c, f) = chan();
    c.sync_commands(&[CommandSpec { name: "tasks", help: "List open tasks" }]).unwrap();
    assert_eq!(f.methods(), ["setMyCommands", "setMyCommands"]);
    let scopes: Vec<Value> = (0..2).map(|i| f.call_at(i).1["scope"]["type"].clone()).collect();
    assert_eq!(scopes, [json!("all_private_chats"), json!("default")]);
    assert_eq!(f.call_at(0).1["commands"], json!([{"command": "tasks", "description": "List open tasks"}]));
}

#[test]
fn answer_tap_answers_the_callback_query() {
    let (c, f) = chan();
    c.answer_tap("q1", &text("Done")).unwrap();
    assert_eq!(f.call_at(0).0, "answerCallbackQuery");
    assert_eq!(f.call_at(0).1, json!({"callback_query_id": "q1", "text": "Done"}));
}

#[test]
fn identity_gives_the_handle_or_the_id() {
    let (c, f) = chan();
    assert_eq!(c.identity().unwrap(), "@lobstah_bot");
    f.then("getMe", ok(&json!({"id": 77})));
    assert_eq!(c.identity().unwrap(), "77");
}

#[test]
fn send_file_uploads_a_photo_with_a_redacted_name_and_caption() {
    let (c, f) = chan();
    let got = c.send_file(&surface(), &text("shot.png"), "png", b"AB", &text("cap")).unwrap();
    assert_eq!(got.id.as_str(), "8");
    let (m, body, _) = f.call_at(0);
    let sent = body.as_str().unwrap().to_owned();
    assert_eq!(m, "sendPhoto");
    assert!(sent.contains("name=\"caption\"\r\n\r\ncap\r\n") && sent.contains("filename=\"shot.png\""));
    assert!(sent.contains("name=\"message_thread_id\"\r\n\r\n9\r\n"));
    let big = vec![0_u8; 10_485_761];
    assert!(matches!(c.send_file(&surface(), &text("a.png"), "png", &big, &text("")), Err(DeliveryError::Rejected(_))));
    assert_eq!(f.methods().len(), 1);
}

#[test]
fn a_foreign_or_broken_surface_is_refused_before_any_call() {
    let (c, f) = chan();
    let mut other = surface(); // no-mut: one field is changed
    other.channel = lobstah_delivery::ChannelName::parse("slack").unwrap(); // no-mut: one field is changed
    assert!(matches!(c.typing(&other), Err(DeliveryError::Rejected(_))));
    let junk = SurfaceRef { thread: lobstah_delivery::ThreadId::parse("1700.5").unwrap(), ..surface() };
    assert!(matches!(c.send(&junk, &plain("x")), Err(DeliveryError::Rejected(_))));
    assert!(f.methods().is_empty());
}

#[test]
fn each_failure_class_maps_to_one_delivery_error() {
    let cases = [
        (Ok(fail(400, "Bad Request: message thread not found", None)), DeliveryError::Gone),
        (Ok(fail(400, "Bad Request: TOPIC_ID_INVALID", None)), DeliveryError::Gone),
        (Ok(fail(429, "Too Many Requests", Some(7))), DeliveryError::Retry { after_ms: 7000 }),
        (Ok(fail(400, "Bad Request: TOPIC_NOT_MODIFIED", None)), DeliveryError::Unchanged),
        (Ok(fail(401, "Unauthorized", None)), DeliveryError::Auth),
        (Ok(fail(500, "Internal secret body", None)), DeliveryError::Down("Bot API code 500".into())),
        (Ok(fail(429, "Too Many Requests", None)), DeliveryError::Down("Bot API code 429".into())),
        (Ok(fail(403, "Forbidden: secret body", None)), DeliveryError::Rejected("Bot API code 403".into())),
        (Err(TelegramError::Timeout), DeliveryError::Down("Telegram did not answer in time".into())),
        (Err(TelegramError::Unreachable), DeliveryError::Down("Telegram is not reachable".into())),
    ];
    for (reply, want) in cases {
        let (c, f) = chan();
        f.then_reply("sendMessage", reply);
        assert_eq!(c.send(&surface(), &plain("x")), Err(want.clone()), "{want}");
    }
}

#[test]
fn no_method_deletes_a_topic() {
    let (c, f) = chan();
    c.open_surface(&title(), Icon::Done).unwrap();
    c.close(&surface()).unwrap();
    c.reopen(&surface()).unwrap();
    c.set_state(&surface(), &title(), Icon::Error).unwrap();
    assert!(f.methods().iter().all(|m| !m.starts_with("delete")));
}

#[test]
fn retitle_edits_only_the_title_and_reports_an_unchanged_one() {
    let (c, f) = chan();
    c.retitle(&surface(), &title()).unwrap();
    assert_eq!(f.methods(), ["editForumTopic"]);
    f.then("editForumTopic", fail(400, "Bad Request: TOPIC_NOT_MODIFIED", None));
    assert_eq!(c.retitle(&surface(), &title()), Err(DeliveryError::Unchanged));
}

#[test]
fn a_failed_icon_list_is_not_fetched_again_at_once() {
    let (c, f) = chan();
    f.then("getForumTopicIconStickers", fail(500, "x", None));
    assert!(c.set_state(&surface(), &title(), Icon::Working).is_err());
    assert!(c.set_state(&surface(), &title(), Icon::Working).is_err());
    let n = f.methods().iter().filter(|m| *m == "getForumTopicIconStickers").count();
    assert_eq!(n, 1);
}

#[test]
fn open_surface_with_the_default_icon_makes_no_icon_call() {
    let (c, f) = chan();
    c.open_surface(&title(), Icon::Default).unwrap();
    assert_eq!(f.methods(), ["createForumTopic"]);
}

#[test]
fn a_redacted_file_name_keeps_the_content_type_of_its_extension() {
    let (c, f) = chan();
    c.send_file(&surface(), &text("[redacted]"), "png", b"AB", &text("")).unwrap();
    let sent = f.call_at(0).1.as_str().unwrap().to_owned();
    assert!(sent.contains("image/png") && sent.contains("filename=\"[redacted]\""), "{sent}");
}

const ICON_EDIT: &str = "editForumTopic";
const ICON_LIST: &str = "getForumTopicIconStickers";

#[test]
fn set_icon_with_the_default_icon_sends_the_empty_id_and_no_list_fetch() {
    let (c, f) = chan();
    assert_eq!(c.set_icon(&surface(), Icon::Default), Ok(IconSet::Set));
    assert_eq!(f.methods(), [ICON_EDIT]);
    assert_eq!(f.call_at(0).1, json!({"chat_id": CHAT, "message_thread_id": 9, "icon_custom_emoji_id": ""}));
}

#[test]
fn set_icon_with_a_known_icon_fetches_the_list_once_and_edits_with_only_the_icon_id() {
    let (c, f) = chan();
    assert_eq!(c.set_icon(&surface(), Icon::Working), Ok(IconSet::Set));
    assert_eq!(c.set_icon(&surface(), Icon::Working), Ok(IconSet::Set));
    assert_eq!(f.methods(), [ICON_LIST, ICON_EDIT, ICON_EDIT]);
    assert_eq!(f.call_at(1).1, json!({"chat_id": CHAT, "message_thread_id": 9, "icon_custom_emoji_id": "E1"}));
}

#[test]
fn set_icon_is_missing_when_the_list_fails_or_lacks_the_emoji_and_makes_no_edit() {
    let (c, f) = chan();
    f.then(ICON_LIST, fail(500, "x", None));
    assert_eq!(c.set_icon(&surface(), Icon::Working), Ok(IconSet::Missing));
    assert_eq!(f.methods(), [ICON_LIST]);
    let (c, f) = chan();
    assert_eq!(c.set_icon(&surface(), Icon::Done), Ok(IconSet::Missing));
    assert_eq!(f.methods(), [ICON_LIST]);
}

#[test]
fn set_icon_maps_an_edit_failure_as_map_error_does() {
    let cases = [
        (fail(400, "Bad Request: message thread not found", None), DeliveryError::Gone),
        (fail(400, "Bad Request: TOPIC_NOT_MODIFIED", None), DeliveryError::Unchanged),
        (fail(429, "Too Many Requests", Some(7)), DeliveryError::Retry { after_ms: 7000 }),
        (fail(401, "Unauthorized", None), DeliveryError::Auth),
        (fail(500, "Internal secret body", None), DeliveryError::Down("Bot API code 500".into())),
        (fail(403, "Forbidden: secret body", None), DeliveryError::Rejected("Bot API code 403".into())),
    ];
    for (reply, want) in cases {
        let (c, f) = chan();
        f.then(ICON_EDIT, reply);
        assert_eq!(c.set_icon(&surface(), Icon::Default), Err(want.clone()), "{want}");
    }
}
