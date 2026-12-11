//! `Inbound::poll` over the fake wire.

use std::sync::Arc;

use lobstah_delivery::{ActionId, InKind, Inbound, MessageRef};
use serde_json::{Value, json};

use crate::client::BotClient;
use crate::deliver_in::TelegramInbound;
use crate::deliver_tests::{Fake, fail, ok};
use crate::ids;

fn inbound() -> (TelegramInbound<Arc<Fake>>, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    (TelegramInbound::new(BotClient::new(Arc::clone(&fake))), fake)
}

fn msg(extra: &Value) -> Value {
    let mut m = json!({"message_id": 40, "chat": {"id": 22}, "from": {"id": 11}, "message_thread_id": 7, "is_topic_message": true}); // no-mut: fields merged below
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    m
}

fn update(id: i64, message: &Value) -> Value {
    json!({"update_id": id, "message": message})
}

#[test]
fn a_text_message_carries_sender_surface_key_and_the_next_cursor() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", ok(&json!([update(100, &msg(&json!({"text": "hello"})))])));
    let b = p.poll(Some("90"), 25).unwrap();
    assert_eq!(f.call_at(0).1["offset"], 90);
    assert_eq!(f.call_at(0).1["timeout"], 25);
    assert_eq!(b.next_cursor.as_deref(), Some("101"));
    let e = &b.events[0];
    assert_eq!(e.key, "100");
    assert_eq!((e.from.as_ref().map(|u| u.as_str()), e.bot), (Some("11"), false));
    assert_eq!(e.surface, Some(ids::surface(22, 7)));
    assert_eq!(e.kind, InKind::Text { text: "hello".into() });
}

#[test]
fn a_message_in_general_lands_on_thread_zero() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    let m = msg(&json!({"text": "new", "message_thread_id": 1, "is_topic_message": false}));
    f.then("getUpdates", ok(&json!([update(5, &m)])));
    assert_eq!(p.poll(None, 0).unwrap().events[0].surface, Some(ids::surface(22, 0)));
    assert_eq!(f.call_at(0).1["offset"], 0);
}

#[test]
fn a_button_tap_carries_the_action_the_token_and_the_message() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    let cb = json!({"update_id": 6, "callback_query": {"id": "q1", "data": "r:1:0", "from": {"id": 11}, "message": msg(&json!({}))}});
    f.then("getUpdates", ok(&json!([cb])));
    let e = p.poll(Some("0"), 1).unwrap().events.remove(0);
    let on = MessageRef { surface: ids::surface(22, 7), id: ids::message(40) };
    assert_eq!(e.kind, InKind::Tap { action: ActionId::parse("r:1:0").unwrap(), on, token: "q1".into() });
    assert_eq!(e.surface, Some(ids::surface(22, 7)));
}

#[test]
fn a_photo_is_unsupported_and_an_edit_keeps_its_kind() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    let photo = update(7, &msg(&json!({"photo": [{"file_id": "x"}]})));
    let edited = json!({"update_id": 8, "edited_message": msg(&json!({"text": "t"}))});
    f.then("getUpdates", ok(&json!([photo, edited])));
    let kinds: Vec<InKind> = p.poll(None, 0).unwrap().events.into_iter().map(|e| e.kind).collect();
    assert_eq!(kinds, [InKind::Unsupported, InKind::Edited]);
}

#[test]
fn a_bot_sender_and_a_missing_sender_are_kept_as_facts() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    let bot = update(9, &msg(&json!({"text": "a", "from": {"id": 3, "is_bot": true}})));
    let none = update(10, &json!({"message_id": 1, "chat": {"id": 22}, "text": "b"}));
    f.then("getUpdates", ok(&json!([bot, none])));
    let ev = p.poll(None, 0).unwrap().events;
    assert!(ev[0].bot && ev[0].from.is_some());
    assert!(ev[1].from.is_none());
}

#[test]
fn a_service_message_is_left_out_but_the_cursor_moves_past_it() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", ok(&json!([update(11, &msg(&json!({"pinned_message": {}})))])));
    let b = p.poll(Some("5"), 0).unwrap();
    assert!(b.events.is_empty());
    assert_eq!(b.next_cursor.as_deref(), Some("12"));
}

#[test]
fn an_empty_batch_keeps_the_cursor() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", ok(&json!([])));
    let b = p.poll(Some("42"), 0).unwrap();
    assert!(b.events.is_empty());
    assert_eq!(b.next_cursor.as_deref(), Some("42"));
    f.then("getUpdates", ok(&json!([])));
    assert_eq!(p.poll(None, 0).unwrap().next_cursor, None);
}

#[test]
fn the_cursor_moves_forward_over_many_updates_in_order() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then(
        "getUpdates",
        ok(&json!([update(20, &msg(&json!({"text": "a"}))), update(21, &msg(&json!({"text": "b"})))])),
    );
    let b = p.poll(Some("20"), 0).unwrap();
    assert_eq!(b.events.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["20", "21"]);
    assert_eq!(b.next_cursor.as_deref(), Some("22"));
}

#[test]
fn a_bad_cursor_and_api_errors_map_to_delivery_errors() {
    use lobstah_delivery::DeliveryError as D;
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    assert!(matches!(p.poll(Some("x"), 0), Err(D::Rejected(_))));
    assert!(f.methods().is_empty());
    f.then("getUpdates", fail(409, "Conflict", None));
    assert_eq!(p.poll(None, 0), Err(D::Rejected("Bot API code 409".into())));
    f.then("getUpdates", fail(401, "Unauthorized", None));
    assert_eq!(p.poll(None, 0), Err(D::Auth));
}
