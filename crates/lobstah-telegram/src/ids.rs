//! Telegram numbers to and from the neutral text ids of the channel store.
//!
//! The text is plain decimal, the form migration 24 wrote. A zero id has no text: the `_opt` functions give `None`
//! for it, as the empty column does. Text that is not a number gives `None`, never a panic.

use lobstah_core::channel::ids::{AreaId, ChannelName, MessageId, ThreadId};
use lobstah_core::channel::surface::SurfaceRef;

/// The channel name of every Telegram row.
pub const CHANNEL: ChannelName = ChannelName::from_static("telegram");

/// The area of a chat id. A group chat id is negative.
#[must_use]
pub fn area(chat_id: i64) -> AreaId {
    AreaId::from_number(chat_id)
}

/// The thread of a topic id.
#[must_use]
pub fn thread(thread_id: i64) -> ThreadId {
    ThreadId::from_number(thread_id)
}

/// The message id as text.
#[must_use]
pub fn message(message_id: i64) -> MessageId {
    MessageId::from_number(message_id)
}

/// The area of a chat id, or `None` for 0.
#[must_use]
pub fn area_opt(chat_id: i64) -> Option<AreaId> {
    (chat_id != 0).then(|| area(chat_id))
}

/// The thread of a topic id, or `None` for 0 (the top level of the chat).
#[must_use]
pub fn thread_opt(thread_id: i64) -> Option<ThreadId> {
    (thread_id != 0).then(|| thread(thread_id))
}

/// The Telegram place of a chat id and a topic id.
#[must_use]
pub fn surface(chat_id: i64, thread_id: i64) -> SurfaceRef {
    SurfaceRef { channel: CHANNEL, area: area(chat_id), thread: thread(thread_id) }
}

/// The chat id of an area, or `None` when the text is not a number.
#[must_use]
pub fn chat_id(area: &AreaId) -> Option<i64> {
    area.as_str().parse().ok()
}

/// The topic id of a thread, or `None` when the text is not a number.
#[must_use]
pub fn thread_id(thread: &ThreadId) -> Option<i64> {
    thread.as_str().parse().ok()
}

/// The message id of a message text, or `None` when the text is not a number.
#[must_use]
pub fn message_id(message: &MessageId) -> Option<i64> {
    message.as_str().parse().ok()
}

/// The chat id of an optional area: 0 when absent, `None` when the text is not a number.
#[must_use]
pub fn chat_id_or_zero(area: Option<&AreaId>) -> Option<i64> {
    area.map_or(Some(0), chat_id)
}

/// The topic id of an optional thread: 0 when absent, `None` when the text is not a number.
#[must_use]
pub fn thread_id_or_zero(thread: Option<&ThreadId>) -> Option<i64> {
    thread.map_or(Some(0), thread_id)
}

/// The chat id and topic id of a place, or `None` when either is not a number.
#[must_use]
pub fn ids_of(at: &SurfaceRef) -> Option<(i64, i64)> {
    Some((chat_id(&at.area)?, thread_id(&at.thread)?))
}

/// The cursor text of an update offset.
#[must_use]
pub fn cursor(offset: i64) -> String {
    format!("{offset}")
}

/// The update offset of a cursor text, or `None` when the text is not a number.
#[must_use]
pub fn offset(cursor: &str) -> Option<i64> {
    cursor.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUP: i64 = -1_001_234_567_890;

    #[test]
    fn the_channel_constant_is_a_valid_name() {
        assert_eq!(ChannelName::parse(CHANNEL.as_str()), Ok(CHANNEL));
        assert_eq!(CHANNEL.as_str(), "telegram");
    }

    #[test]
    fn ids_round_trip_as_plain_decimal_text() {
        for n in [1, 7, 501, GROUP, 9_007_199_254_740_993, i64::MAX, i64::MIN] {
            assert_eq!(chat_id(&area(n)), Some(n));
            assert_eq!(thread_id(&thread(n)), Some(n));
            assert_eq!(message_id(&message(n)), Some(n));
        }
        assert_eq!(area(GROUP).as_str(), "-1001234567890");
        assert_eq!(thread(501).as_str(), "501");
    }

    #[test]
    fn a_surface_holds_the_channel_and_both_ids() {
        let at = surface(GROUP, 9);
        assert_eq!((at.channel.as_str(), at.area.as_str(), at.thread.as_str()), ("telegram", "-1001234567890", "9"));
        assert_eq!(ids_of(&at), Some((GROUP, 9)));
    }

    #[test]
    fn zero_is_absent_in_the_opt_forms_and_present_in_the_plain_forms() {
        assert_eq!(area_opt(0), None);
        assert_eq!(thread_opt(0), None);
        assert_eq!(area_opt(GROUP).map(|a| chat_id(&a)), Some(Some(GROUP)));
        assert_eq!(thread_opt(-1).map(|t| thread_id(&t)), Some(Some(-1)));
        assert_eq!(area(0).as_str(), "0");
        assert_eq!(chat_id_or_zero(None), Some(0));
        assert_eq!(thread_id_or_zero(None), Some(0));
        assert_eq!(chat_id_or_zero(area_opt(5).as_ref()), Some(5));
        assert_eq!(thread_id_or_zero(thread_opt(6).as_ref()), Some(6));
    }

    #[test]
    fn text_that_is_not_a_number_gives_none() {
        let junk = AreaId::parse("-100abc").unwrap();
        assert_eq!(chat_id(&junk), None);
        assert_eq!(chat_id_or_zero(Some(&junk)), None);
        assert_eq!(thread_id(&ThreadId::parse("1700000000.000100").unwrap()), None);
        assert_eq!(message_id(&MessageId::parse("9223372036854775808").unwrap()), None, "over i64");
        assert_eq!(ids_of(&SurfaceRef { area: junk, ..surface(1, 2) }), None);
        assert_eq!(offset(""), None);
        assert_eq!(offset("x"), None);
        assert_eq!(offset(" 5"), None);
    }

    #[test]
    fn the_cursor_round_trips() {
        assert_eq!(cursor(0), "0");
        assert_eq!(cursor(-5), "-5");
        for n in [0, 10, GROUP, i64::MAX] {
            assert_eq!(offset(&cursor(n)), Some(n));
        }
    }
}
