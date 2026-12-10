use super::*;
use alloc::string::ToString;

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
fn every_id_error_has_plain_text() {
    assert_eq!(IdError::Empty.to_string(), "the id is empty");
    assert_eq!(IdError::TooLong.to_string(), "the id is too long");
    assert_eq!(IdError::Control.to_string(), "the id holds a control character");
    assert_eq!(IdError::BadName.to_string(), "the channel name has a character outside a-z, 0-9 and -");
}

#[test]
fn from_number_is_plain_decimal_and_valid() {
    assert_eq!(AreaId::from_number(-1_001_234_567_890).as_str(), "-1001234567890");
    assert_eq!(ThreadId::from_number(0).as_str(), "0");
    assert_eq!(AreaId::parse(AreaId::from_number(i64::MIN).as_str()), Ok(AreaId::from_number(i64::MIN)));
}

#[test]
fn a_static_name_equals_the_parsed_one() {
    const NAME: ChannelName = ChannelName::from_static("chat-a");
    assert_eq!(ChannelName::parse("chat-a"), Ok(NAME));
    assert_eq!(NAME.as_str(), "chat-a");
}
