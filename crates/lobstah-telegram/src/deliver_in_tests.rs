//! `Inbound::poll` over the fake wire.

use std::sync::Arc;

use lobstah_delivery::{ActionId, InKind, Inbound, MessageRef, UserRef};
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

fn too_large(f: &Fake, times: usize) {
    for _ in 0..times {
        f.then_reply("getUpdates", Err(crate::error::TelegramError::TooLarge));
    }
}

#[test]
fn the_body_carries_the_limit_the_wait_and_the_two_kinds() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", ok(&json!([])));
    p.poll(None, 25).unwrap();
    let (method, body, timeout) = f.call_at(0);
    assert_eq!((method.as_str(), timeout), ("getUpdates", crate::transport::GET_UPDATES_TIMEOUT));
    assert_eq!((&body["limit"], &body["timeout"]), (&json!(10), &json!(25)));
    assert_eq!(body["allowed_updates"], json!(["message", "callback_query"]));
    assert_eq!(crate::client::UPDATES_LIMIT, 10);
}

#[test]
fn an_over_cap_batch_falls_back_to_limit_one() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    too_large(&f, 1);
    f.then("getUpdates", ok(&json!([update(5, &msg(&json!({"text": "t"})))])));
    let b = p.poll(Some("5"), 25).unwrap();
    assert_eq!((f.call_at(0).1["limit"].clone(), f.call_at(1).1["limit"].clone()), (json!(10), json!(1)));
    assert_eq!((f.call_at(0).1["offset"].clone(), f.call_at(1).1["offset"].clone()), (json!(5), json!(5)));
    assert_eq!((b.events.len(), b.next_cursor.as_deref()), (1, Some("6")));
    assert_eq!(b.events[0].after.as_deref(), Some("6"));
}

#[test]
fn an_over_cap_single_update_is_a_skipped_item_and_the_cursor_moves_one() {
    use lobstah_delivery::{SkipWhy, Skipped};
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    too_large(&f, 2);
    let b = p.poll(Some("7"), 25).unwrap();
    assert_eq!((f.call_at(0).1["limit"].clone(), f.call_at(1).1["limit"].clone()), (json!(10), json!(1)));
    assert!(b.events.is_empty());
    assert_eq!(b.skipped, vec![Skipped { key: "7".into(), from: None, why: SkipWhy::TooLarge }]);
    assert_eq!(b.next_cursor.as_deref(), Some("8"));
}

#[test]
fn an_over_cap_update_at_offset_zero_is_not_skipped() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    too_large(&f, 2);
    let b = p.poll(None, 25).unwrap();
    assert_eq!(b.skipped.len(), 1);
    assert_eq!(b.next_cursor, None);
    assert_eq!(f.call_at(1).1["offset"], 0);
}

#[test]
fn an_item_without_an_integer_id_is_a_malformed_skip() {
    use lobstah_delivery::SkipWhy;
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", ok(&json!([{"update_id": "7"}])));
    let b = p.poll(Some("5"), 25).unwrap();
    assert!(b.events.is_empty());
    let why: Vec<_> = b.skipped.iter().map(|s| (s.key.as_str(), s.why)).collect();
    assert_eq!(why, [("", SkipWhy::Malformed)]);
}

#[test]
fn a_service_message_is_an_ignored_event_with_its_after_cursor() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", ok(&json!([update(12, &msg(&json!({"pinned_message": {}})))])));
    let b = p.poll(Some("5"), 25).unwrap();
    assert!(b.skipped.is_empty());
    assert_eq!(b.next_cursor.as_deref(), Some("13"));
    let e = &b.events[0];
    assert_eq!((e.key.as_str(), e.kind.clone(), e.after.as_deref()), ("12", InKind::Ignored, Some("13")));
    assert_eq!(e.from.as_ref().map(|u| u.as_str()), Some("11"));
}

#[test]
fn a_float_sender_is_an_event_with_no_sender() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    let float = json!({"update_id": 3, "message": {"from": {"id": 1.5}, "chat": {"id": 22}}});
    f.then("getUpdates", ok(&json!([float])));
    let b = p.poll(Some("3"), 25).unwrap();
    assert!(b.skipped.is_empty(), "{b:?}");
    assert_eq!((b.events[0].key.as_str(), b.events[0].from.is_none()), ("3", true));
}

#[test]
fn a_kind_the_bot_never_asks_for_is_an_ignored_event() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", ok(&json!([{"update_id": 4, "poll": {}}])));
    let b = p.poll(Some("4"), 25).unwrap();
    assert!(b.skipped.is_empty(), "{b:?}");
    assert_eq!((b.events[0].kind.clone(), b.events[0].after.as_deref()), (InKind::Ignored, Some("5")));
}

#[test]
fn a_409_waits_the_cap_and_any_other_refusal_waits_a_backoff_step() {
    use lobstah_delivery::DeliveryError as D;
    for (code, rejected) in [(409, true), (400, false), (403, false), (418, false), (0, false)] {
        let (mut p, f) = inbound(); // no-mut: poll takes &mut self
        f.then("getUpdates", fail(code, "x", None));
        let got = p.poll(None, 0).unwrap_err();
        assert_eq!(matches!(got, D::Rejected(_)), rejected, "{code}: {got:?}");
        assert_eq!(matches!(got, D::Down(_)), !rejected, "{code}: {got:?}");
    }
}

#[test]
fn a_down_poll_names_the_call_and_holds_only_the_short_reason() {
    use crate::error::TelegramError as E;
    use lobstah_delivery::DeliveryError as D;
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", fail(500, "secret description", None));
    assert_eq!(p.poll(None, 0), Err(D::Down("getUpdates failed: Bot API code 500".into())));
    f.then_reply("getUpdates", Err(E::Unreachable));
    let got = p.poll(None, 0).unwrap_err();
    assert_eq!(got, D::Down("getUpdates failed: Telegram is not reachable".into()));
}

#[test]
fn the_stash_is_cleared_when_a_poll_fails() {
    let fake = Arc::new(Fake::default());
    let stash = Arc::new(crate::deliver_in::Stash::default());
    let mut p = TelegramInbound::with_stash(BotClient::new(Arc::clone(&fake)), Arc::clone(&stash)); // no-mut: poll takes &mut self
    fake.then("getUpdates", ok(&json!([update(9, &msg(&json!({"text": "a"})))])));
    p.poll(None, 0).unwrap();
    assert!(stash.find("9").is_some());
    fake.then("getUpdates", fail(400, "x", None));
    assert!(p.poll(Some("10"), 0).is_err());
    assert!(stash.find("9").is_none());
}

#[test]
fn the_stash_holds_the_last_batch_only() {
    let fake = Arc::new(Fake::default());
    let stash = Arc::new(crate::deliver_in::Stash::default());
    let mut p = TelegramInbound::with_stash(BotClient::new(Arc::clone(&fake)), Arc::clone(&stash)); // no-mut: poll takes &mut self
    fake.then("getUpdates", ok(&json!([update(9, &msg(&json!({"text": "a"})))])));
    p.poll(None, 0).unwrap();
    assert_eq!(stash.find("9").map(|i| i.facts.update_id), Some(9));
    assert!(stash.find("10").is_none());
    fake.then("getUpdates", ok(&json!([update(10, &msg(&json!({"text": "b"})))])));
    p.poll(None, 0).unwrap();
    assert!(stash.find("9").is_none());
    assert_eq!(stash.find("10").map(|i| i.facts.update_id), Some(10));
}

#[test]
fn a_general_reply_has_no_thread_id_and_a_topic_reply_has_one() {
    let fake = Arc::new(Fake::default());
    let client = BotClient::new(Arc::clone(&fake));
    let text = lobstah_core::channel::Outgoing::new("fixed");
    fake.then("sendMessage", ok(&json!({"message_id": 5})));
    fake.then("sendMessage", ok(&json!({"message_id": 6})));
    client.send_message(22, 0, &text, true).unwrap();
    client.send_message(22, 7, &text, true).unwrap();
    assert!(fake.call_at(0).1.get("message_thread_id").is_none());
    assert_eq!(fake.call_at(1).1["message_thread_id"], 7);
}

#[test]
fn a_tap_with_no_readable_button_id_is_a_bad_tap_with_its_token() {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    let cb = |id: i64, data: Value| json!({"update_id": id, "callback_query": {"id": "q9", "data": data, "from": {"id": 11}, "message": msg(&json!({}))}});
    let nodata =
        json!({"update_id": 7, "callback_query": {"id": "q9", "from": {"id": 11}, "message": msg(&json!({}))}});
    f.then("getUpdates", ok(&json!([nodata, cb(8, json!(""))])));
    let on = MessageRef { surface: ids::surface(22, 7), id: ids::message(40) };
    let kinds: Vec<InKind> = p.poll(None, 0).unwrap().events.into_iter().map(|e| e.kind).collect();
    let want = InKind::BadTap { on, token: "q9".into() };
    assert_eq!(kinds, [want.clone(), want]);
}

/// Base `route_update` ignored a callback query that `callback()` could not read, so it gets no reply.
fn ignored_tap(query: &Value) {
    let (mut p, f) = inbound(); // no-mut: poll takes &mut self
    f.then("getUpdates", ok(&json!([{"update_id": 7, "callback_query": query}])));
    let events = p.poll(None, 0).unwrap().events;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, InKind::Ignored);
    assert_eq!(events[0].from, Some(UserRef::from_number(11)));
    assert_eq!(events[0].surface, Some(ids::surface(22, 0)));
}

#[test]
fn a_tap_on_a_message_with_no_id_is_ignored_in_its_place() {
    let mut m = msg(&json!({})); // no-mut: the id is removed below
    m.as_object_mut().unwrap().remove("message_id");
    ignored_tap(&json!({"id": "q9", "data": "r:1:0", "from": {"id": 11}, "message": m}));
}

#[test]
fn a_tap_with_no_query_id_is_ignored_in_its_place() {
    ignored_tap(&json!({"data": "r:1:0", "from": {"id": 11}, "message": msg(&json!({}))}));
}
