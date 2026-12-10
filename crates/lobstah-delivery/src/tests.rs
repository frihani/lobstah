use super::*;

fn limits(max_text: usize) -> Limits {
    Limits {
        max_text,
        max_action_id: MAX_ACTION_ID_BYTES,
        min_send_gap_ms: 0,
        typing: false,
        state_icon: false,
        command_menu: false,
        edit: false,
        files_in: false,
        files_out: false,
    }
}

#[test]
fn id_accepts_plain_text() {
    assert_eq!(AreaId::parse("-1001234").unwrap().as_str(), "-1001234");
    assert_eq!(ThreadId::parse("1700000000.000100").unwrap().to_string(), "1700000000.000100");
}

#[test]
fn id_refuses_empty_control_and_long() {
    assert_eq!(MessageId::parse(""), Err(IdError::Empty));
    assert_eq!(MessageId::parse("a\nb"), Err(IdError::Control));
    assert_eq!(UserRef::parse(&"x".repeat(MAX_ID_BYTES)).map(|_| ()), Ok(()));
    assert_eq!(UserRef::parse(&"x".repeat(MAX_ID_BYTES + 1)), Err(IdError::TooLong));
}

#[test]
fn action_id_stops_at_64_bytes() {
    assert!(ActionId::parse(&"a".repeat(MAX_ACTION_ID_BYTES)).is_ok());
    assert_eq!(ActionId::parse(&"a".repeat(MAX_ACTION_ID_BYTES + 1)), Err(IdError::TooLong));
}

#[test]
fn channel_name_allows_lowercase_digits_and_dash() {
    assert!(ChannelName::parse("chat-2").is_ok());
    assert_eq!(ChannelName::parse("Chat"), Err(IdError::BadName));
    assert_eq!(ChannelName::parse("a b"), Err(IdError::BadName));
    assert_eq!(ChannelName::parse(""), Err(IdError::Empty));
    assert_eq!(ChannelName::parse(&"a".repeat(33)), Err(IdError::TooLong));
}

#[test]
fn text_fits_counts_utf16_units() {
    let l = limits(3);
    assert!(l.text_fits("abc"));
    assert!(!l.text_fits("abcd"));
    // One emoji is two UTF-16 units.
    assert!(l.text_fits("a\u{1F600}"));
    assert!(!l.text_fits("ab\u{1F600}"));
}

#[test]
fn action_fits_follows_the_channel_limit() {
    let strict = Limits { max_action_id: 4, ..limits(10) };
    assert!(strict.action_fits(&ActionId::parse("abcd").unwrap()));
    assert!(!strict.action_fits(&ActionId::parse("abcde").unwrap()));
}

#[test]
fn error_text_is_plain() {
    assert_eq!(DeliveryError::Retry { after_ms: 5 }.to_string(), "retry after 5 ms");
    assert_eq!(DeliveryError::Gone.to_string(), "the surface or message is gone");
}

#[test]
fn every_delivery_error_has_plain_text() {
    assert_eq!(DeliveryError::Rejected("bad".into()).to_string(), "rejected: bad");
    assert_eq!(DeliveryError::Down("offline".into()).to_string(), "channel down: offline");
    assert_eq!(DeliveryError::Retry { after_ms: 0 }.to_string(), "retry after 0 ms");
    assert_eq!(DeliveryError::Gone.to_string(), "the surface or message is gone");
}

#[test]
fn every_id_error_has_plain_text() {
    assert_eq!(IdError::Empty.to_string(), "the id is empty");
    assert_eq!(IdError::TooLong.to_string(), "the id is too long");
    assert_eq!(IdError::Control.to_string(), "the id holds a control character");
    assert_eq!(IdError::BadName.to_string(), "the channel name has a character outside a-z, 0-9 and -");
}
