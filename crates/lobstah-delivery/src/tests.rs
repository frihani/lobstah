use super::*;

fn limits(max_text: usize) -> Limits {
    Limits {
        max_text,
        max_title: 128,
        max_caption: 1024,
        max_file_bytes: 1024,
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
fn the_new_errors_have_plain_text() {
    assert_eq!(DeliveryError::Unchanged.to_string(), "the state is already in place");
    assert_eq!(DeliveryError::Auth.to_string(), "the channel credentials are refused");
}

#[test]
fn a_command_spec_holds_static_text_only() {
    let c = CommandSpec { name: "tasks", help: "List open tasks" };
    assert_eq!((c.name, c.help), ("tasks", "List open tasks"));
    assert_ne!(Urgency::Quick, Urgency::Normal);
}
