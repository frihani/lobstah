use super::*;
use crate::picker::filter::Scope;
use crate::picker::state::State;
use crate::picker::testkit::{item, many, two};

type Row = (&'static str, State, Key, Action, (usize, bool));

type DecodeRow<'a> = (&'a [u8], bool, Decoded);

fn list() -> State {
    State::new("P", many(3), true)
}

fn input() -> State {
    list().with_cursor(0, false)
}

fn text(s: &str) -> Key {
    Key::Text(s.to_owned())
}

fn pos(s: &State) -> (usize, bool) {
    (s.cursor, s.list_focused)
}

#[test]
fn the_list_has_focus_only_when_it_has_rows() {
    assert!(list().list_focused);
    assert!(!State::new("P", Vec::new(), true).list_focused);
}

#[test]
fn key_table_in_list_focus() {
    let at1 = || list().with_cursor(1, true);
    let rows: Vec<Row> = vec![
        ("ctrl-c", at1(), Key::CtrlC, Action::Cancel, (1, true)),
        ("esc cancels", at1(), Key::Esc, Action::Cancel, (1, true)),
        ("enter picks", at1(), Key::Enter, Action::Pick(1), (1, true)),
        ("space previews", at1(), text(" "), Action::Preview(1), (1, true)),
        ("ctrl-r renames", at1(), Key::CtrlR, Action::Rename(1), (1, true)),
        ("ctrl-d deletes", at1(), Key::CtrlD, Action::Delete(1), (1, true)),
        ("ctrl-f", at1(), Key::CtrlF, Action::ToggleDeep, (1, true)),
        ("up", at1(), Key::Up, Action::None, (0, true)),
        ("up at top hands focus to input", list(), Key::Up, Action::None, (0, false)),
        ("down", at1(), Key::Down, Action::None, (2, true)),
        ("down wraps", list().with_cursor(2, true), Key::Down, Action::None, (0, true)),
        ("backspace on empty query", at1(), Key::Backspace, Action::None, (1, true)),
        ("ctrl-a", at1(), Key::CtrlA, Action::None, (0, false)),
        ("text", at1(), text("t"), Action::QueryChanged, (0, false)),
        ("text with a space", at1(), text(" x"), Action::Preview(1), (1, true)),
    ];
    for (name, s, k, want, at) in rows {
        let (next, action) = step(s, &k);
        assert_eq!((action, pos(&next)), (want, at), "{name}");
    }
}

#[test]
fn key_table_in_input_focus() {
    let rows: Vec<Row> = vec![
        ("ctrl-c", input(), Key::CtrlC, Action::Cancel, (0, false)),
        ("enter moves focus", input(), Key::Enter, Action::None, (0, true)),
        ("enter with no rows", State::new("P", Vec::new(), true), Key::Enter, Action::None, (0, false)),
        ("esc with rows and empty query", input(), Key::Esc, Action::None, (0, true)),
        ("esc with nothing", State::new("P", Vec::new(), true), Key::Esc, Action::None, (0, false)),
        ("space goes to the query", input(), text(" "), Action::QueryChanged, (0, false)),
        ("ctrl-r dropped", input(), Key::CtrlR, Action::None, (0, false)),
        ("ctrl-d dropped", input(), Key::CtrlD, Action::None, (0, false)),
        ("ctrl-f", input(), Key::CtrlF, Action::ToggleDeep, (0, false)),
        ("up does nothing", input(), Key::Up, Action::None, (0, false)),
        ("down moves focus to row 0", input(), Key::Down, Action::None, (0, true)),
        (
            "down with no rows",
            State::new("P", Vec::new(), true).with_cursor(0, false),
            Key::Down,
            Action::None,
            (0, false),
        ),
        ("backspace on empty query", input(), Key::Backspace, Action::None, (0, false)),
        ("ctrl-a", input(), Key::CtrlA, Action::None, (0, false)),
    ];
    for (name, s, k, want, at) in rows {
        let (next, action) = step(s, &k);
        assert_eq!((action, pos(&next)), (want, at), "{name}");
    }
}

#[test]
fn esc_in_input_focus_clears_the_query_first() {
    let (s, a) = step(input().with_query("task 0".to_owned()), &Key::Esc);
    assert_eq!((s.query.as_str(), a, s.visible.len()), ("", Action::QueryChanged, 3));
}

#[test]
fn enter_in_input_focus_does_not_pick() {
    let (s, a) = step(input(), &Key::Enter);
    assert_eq!((a, s.list_focused), (Action::None, true));
}

#[test]
fn esc_in_list_focus_cancels() {
    assert_eq!(step(list(), &Key::Esc).1, Action::Cancel);
}

#[test]
fn typing_filters_and_resets_the_cursor() {
    let (s, a) = step(list().with_cursor(2, true), &text("task 02"));
    assert_eq!(
        (s.query.as_str(), a, s.visible.clone(), pos(&s)),
        ("task 02", Action::QueryChanged, vec![1], (0, false))
    );
}

#[test]
fn query_terms_match_in_any_order_and_case() {
    let s =
        State::new("P", vec![item("Orchard merge", "a1", "LIVE", true, 1), item("Other", "b2", "LIVE", true, 1)], true);
    assert_eq!(step(s.clone(), &text("MERGE orc")).0.visible, vec![0]);
    assert_eq!(step(s, &text("a1")).0.visible, vec![0]);
}

#[test]
fn non_ascii_text_is_accepted_and_controls_are_not() {
    let (s, _) = step(input(), &text("é"));
    assert_eq!(s.query, "é");
    let (s, a) = step(input(), &text("\u{7}"));
    assert_eq!((s.query.as_str(), a), ("", Action::None));
}

#[test]
fn backspace_removes_the_last_rune_and_returns_focus_to_input() {
    let s = list().with_query("ab".to_owned()).with_cursor(1, true);
    let (s, a) = step(s, &Key::Backspace);
    assert_eq!((s.query.as_str(), a, pos(&s)), ("a", Action::QueryChanged, (0, false)));
    let (s, _) = step(input().with_query("é".to_owned()), &Key::Backspace);
    assert_eq!(s.query, "");
}

#[test]
fn ctrl_a_cycles_the_scope_and_resets_the_cursor() {
    let old = crate::picker::state::Item { lifecycle: "done".to_owned(), ..item("Old", "zz", "PAUSED", false, 5) };
    let done: Vec<_> = many(2).into_iter().chain([old]).collect();
    let s = State::new("P", done, true).with_cursor(1, true);
    assert_eq!(s.visible.len(), 2);
    let (s, a) = step(s, &Key::CtrlA);
    assert_eq!((s.scope, a, s.visible.len(), pos(&s)), (Scope::ByActivityWithDone, Action::None, 3, (0, false)));
    let (s, _) = step(s, &Key::CtrlA);
    assert_eq!((s.scope, s.visible.len()), (Scope::Open, 2));
}

#[test]
fn ctrl_a_cannot_show_done_tasks_when_include_done_is_off() {
    let done = crate::picker::state::Item { lifecycle: "done".to_owned(), ..item("Old", "zz", "PAUSED", false, 5) };
    let (s, _) = step(State::new("P", vec![done], false), &Key::CtrlA);
    assert_eq!((s.scope, s.visible.len()), (Scope::ByActivity, 0));
}

#[test]
fn ctrl_a_twice_gives_the_first_rows() {
    let first = list().visible;
    let (s, _) = step(step(list(), &Key::CtrlA).0, &Key::CtrlA);
    assert_eq!(s.visible, first);
}

#[test]
fn filter_changes_put_the_cursor_on_row_zero_like_go() {
    let s = list().with_cursor(2, true);
    assert_eq!(pos(&step(s, &text("task")).0), (0, false));
}

#[test]
fn state_for_later_units_is_unchanged() {
    for k in [Key::CtrlF, text(" "), Key::CtrlR, Key::CtrlD] {
        let before = list();
        assert_eq!(step(before.clone(), &k).0, before);
    }
}

#[test]
fn two_row_list_is_picked_by_index_into_tasks() {
    let s = State::new("P", two(), true).with_query("merge".to_owned());
    assert_eq!(step(step(s, &Key::Enter).0, &Key::Enter).1, Action::Pick(1));
}

#[test]
fn decode_single_keys() {
    let rows: Vec<DecodeRow> = vec![
        (&[3], false, Decoded::Keys(vec![Key::CtrlC])),
        (&[13], false, Decoded::Keys(vec![Key::Enter])),
        (&[10], false, Decoded::Keys(vec![Key::Enter])),
        (&[1], false, Decoded::Keys(vec![Key::CtrlA])),
        (&[6], false, Decoded::Keys(vec![Key::CtrlF])),
        (&[18], false, Decoded::Keys(vec![Key::CtrlR])),
        (&[4], false, Decoded::Keys(vec![Key::CtrlD])),
        (&[127], false, Decoded::Keys(vec![Key::Backspace])),
        (&[8], false, Decoded::Keys(vec![Key::Backspace])),
        (b"\x1b[A", false, Decoded::Keys(vec![Key::Up])),
        (b"\x1b[B", false, Decoded::Keys(vec![Key::Down])),
        (b" ", false, Decoded::Keys(vec![text(" ")])),
        (b"ab c", false, Decoded::Keys(vec![text("ab c")])),
        ("é".as_bytes(), false, Decoded::Keys(vec![text("é")])),
        (&[0x1b], false, Decoded::NeedMore),
        (b"\x1b[", false, Decoded::NeedMore),
        (&[0x1b], true, Decoded::Keys(vec![Key::Esc])),
        (b"\x1b[C", false, Decoded::Keys(vec![])),
        (b"\x1b[", true, Decoded::Keys(vec![])),
        (b"\x1bOA", false, Decoded::Keys(vec![])),
        (&[0, 2, 5], false, Decoded::Keys(vec![])),
        (b"", false, Decoded::Keys(vec![])),
    ];
    for (bytes, timed_out, want) in rows {
        assert_eq!(decode(bytes, timed_out), want, "{bytes:?}");
    }
}

#[test]
fn decode_a_burst_keeps_every_key() {
    assert_eq!(
        decode(b"ab\x1b[B\x1b[Acd\r", false),
        Decoded::Keys(vec![text("ab"), Key::Down, Key::Up, text("cd"), Key::Enter])
    );
}

#[test]
fn decode_waits_for_a_split_arrow_then_reads_it_whole() {
    assert_eq!(decode(b"\x1b", false), Decoded::NeedMore);
    assert_eq!(decode(b"\x1b[", false), Decoded::NeedMore);
    assert_eq!(decode(b"\x1b[A", false), Decoded::Keys(vec![Key::Up]));
}
