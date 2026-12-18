use super::*;
use crate::picker::testkit::many;

fn keys(bytes: &[u8]) -> Decoded {
    decode(bytes, false)
}

fn ks(v: Vec<Key>) -> Decoded {
    Decoded::Keys(v)
}

#[test]
fn b7_criterion_1_scroll_keys_table() {
    let rows: [(&[u8], Key); 12] = [
        (b"\x1b[5~", Key::PageUp),
        (b"\x1b[6~", Key::PageDown),
        (b"\x1b[5;2~", Key::PageUp),
        (b"\x1b[H", Key::Home),
        (b"\x1b[1~", Key::Home),
        (b"\x1b[7~", Key::Home),
        (b"\x1b[1;5H", Key::Home),
        (b"\x1b[F", Key::End),
        (b"\x1b[4~", Key::End),
        (b"\x1b[8~", Key::End),
        (b"\x1bOH", Key::Home),
        (b"\x1bOF", Key::End),
    ];
    for (bytes, key) in rows {
        assert_eq!(keys(bytes), ks(vec![key]), "{bytes:?}");
    }
}

#[test]
fn arrows_in_both_forms_and_a_burst() {
    assert_eq!(keys(b"\x1b[A\x1b[B\x1b[6~"), ks(vec![Key::Up, Key::Down, Key::PageDown]));
}

#[test]
fn a_split_page_key_waits_and_a_timeout_drops_it() {
    assert_eq!(keys(b"\x1b[5"), Decoded::NeedMore);
    assert_eq!(decode(b"\x1b[5", true), ks(vec![]));
    assert_eq!(keys(b"\x1b[5~"), ks(vec![Key::PageUp]));
}

#[test]
fn ctrl_u_is_a_key() {
    assert_eq!(keys(&[21]), ks(vec![Key::CtrlU]));
}

#[test]
fn the_list_ignores_the_scroll_keys() {
    for k in [Key::PageUp, Key::PageDown, Key::Home, Key::End, Key::CtrlU] {
        let s = State::new("P", many(3), true);
        let (after, action) = step(s.clone(), &k);
        assert_eq!((after, action), (s, Action::None));
    }
}
