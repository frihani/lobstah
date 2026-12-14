//! The list key machine (SPEC B2 rule 25, B3, B4). Pure: `step` takes a state and a key, and returns the
//! new state and what the caller must do. `decode` turns raw bytes into keys.

use super::filter::{backspace, type_into};
use super::state::State;
use super::tty::{Escape, escape};

/// One key of the list picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    CtrlC,
    Esc,
    Enter,
    CtrlA,
    CtrlF,
    CtrlR,
    CtrlD,
    Backspace,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    CtrlU,
    /// A run of printable bytes: typing or a paste. A run that starts with a space is the preview key.
    Text(String),
}

/// What the caller does after a step. An index is a position in `State::tasks`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Redraw only.
    None,
    /// The query changed: restart the deep search timer.
    QueryChanged,
    Pick(usize),
    Cancel,
    /// Ctrl-F. The state is unchanged: the deep search unit owns it.
    ToggleDeep,
    /// Space on a row. The state is unchanged: the preview unit owns it.
    Preview(usize),
    /// Ctrl-R on a row. The state is unchanged: the rename unit owns it.
    Rename(usize),
    /// Ctrl-D on a row. The state is unchanged: the delete unit owns it.
    Delete(usize),
}

/// The result of decoding a chunk of input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decoded {
    Keys(Vec<Key>),
    /// The chunk ends inside an escape sequence. Read again for at most `tty::ESCAPE_WAIT`, then decode the
    /// joined bytes with `timed_out` true when nothing came.
    NeedMore,
}

fn simple(b: u8) -> Option<Key> {
    match b {
        3 => Some(Key::CtrlC),
        10 | 13 => Some(Key::Enter),
        1 => Some(Key::CtrlA),
        6 => Some(Key::CtrlF),
        18 => Some(Key::CtrlR),
        4 => Some(Key::CtrlD),
        21 => Some(Key::CtrlU),
        8 | 127 => Some(Key::Backspace),
        _ => None,
    }
}

/// The scroll keys: `ESC [` or `ESC O`, digits and `;`, then a final byte. Params after the first `;` are ignored.
enum Seq {
    Key(Key, usize),
    Unknown(usize),
    More,
    NoMatch,
}

fn extended(bytes: &[u8]) -> Seq {
    match bytes {
        [0x1b, b'O', b'H', ..] => Seq::Key(Key::Home, 3),
        [0x1b, b'O', b'F', ..] => Seq::Key(Key::End, 3),
        [0x1b, b'[', rest @ ..] => {
            let n = rest.iter().take_while(|b| b.is_ascii_digit() || **b == b';').count();
            if n == 0 && !matches!(rest.first(), Some(b'H' | b'F')) {
                return Seq::NoMatch;
            }
            let Some(&fin) = rest.get(n) else { return Seq::More };
            let first = rest.get(..n).unwrap_or_default().split(|&b| b == b';').next().unwrap_or_default();
            let num = std::str::from_utf8(first).ok().and_then(|t| t.parse::<u32>().ok()).unwrap_or(0);
            match (fin, num) {
                (b'H', _) | (b'~', 1 | 7) => Seq::Key(Key::Home, n + 3),
                (b'F', _) | (b'~', 4 | 8) => Seq::Key(Key::End, n + 3),
                (b'~', 5) => Seq::Key(Key::PageUp, n + 3),
                (b'~', 6) => Seq::Key(Key::PageDown, n + 3),
                _ => Seq::Unknown(n + 3),
            }
        }
        _ => Seq::NoMatch,
    }
}

fn decode_from(bytes: &[u8], timed_out: bool, keys: Vec<Key>) -> Decoded {
    let Some((&first, rest)) = bytes.split_first() else { return Decoded::Keys(keys) };
    let with = |k: Key| keys.iter().cloned().chain([k]).collect::<Vec<_>>();
    if first == 0x1b {
        match extended(bytes) {
            Seq::Key(k, n) => return decode_from(bytes.get(n..).unwrap_or_default(), timed_out, with(k)),
            Seq::Unknown(n) => return decode_from(bytes.get(n..).unwrap_or_default(), timed_out, keys),
            Seq::More if !timed_out => return Decoded::NeedMore,
            Seq::More => return Decoded::Keys(keys),
            Seq::NoMatch => {}
        }
        return match escape(bytes, timed_out) {
            Escape::Incomplete => Decoded::NeedMore,
            Escape::Esc if rest.is_empty() => Decoded::Keys(with(Key::Esc)),
            // An escape run the picker does not handle is dropped, not typed (Go, B2 rule 26).
            Escape::Esc => Decoded::Keys(keys),
            Escape::Up => decode_from(bytes.get(3..).unwrap_or_default(), timed_out, with(Key::Up)),
            Escape::Down => decode_from(bytes.get(3..).unwrap_or_default(), timed_out, with(Key::Down)),
            Escape::Unknown(n) => decode_from(bytes.get(n..).unwrap_or_default(), timed_out, keys),
        };
    }
    if let Some(k) = simple(first) {
        return decode_from(rest, timed_out, with(k));
    }
    if first < 0x20 {
        return decode_from(rest, timed_out, keys);
    }
    let len = bytes.iter().take_while(|&&b| b >= 0x20 && b != 0x7f && b != 0x1b).count();
    let (run, tail) = bytes.split_at(len);
    decode_from(tail, timed_out, with(Key::Text(String::from_utf8_lossy(run).into_owned())))
}

/// Raw input bytes to keys. UTF-8 is accepted (decision 5). A partly read multi-byte letter is dropped.
#[must_use]
pub fn decode(bytes: &[u8], timed_out: bool) -> Decoded {
    decode_from(bytes, timed_out, Vec::new())
}

fn has_rows(s: &State) -> bool {
    !s.visible.is_empty()
}

fn on_row(s: State, make: fn(usize) -> Action) -> (State, Action) {
    match (s.list_focused, s.current()) {
        (true, Some(i)) => (s, make(i)),
        _ => (s, Action::None),
    }
}

fn typed(s: State, text: &str) -> (State, Action) {
    let query = type_into(&s.query, text.as_bytes());
    if query.chars().count() == s.query.chars().count() {
        return (s, Action::None);
    }
    (s.with_query(query), Action::QueryChanged)
}

fn up(s: State) -> State {
    match (s.list_focused, s.cursor) {
        (false, _) => s,
        (true, 0) => {
            let cursor = s.cursor;
            s.with_cursor(cursor, false)
        }
        (true, c) => s.with_cursor(c - 1, true),
    }
}

fn down(s: State) -> State {
    match (s.list_focused, has_rows(&s)) {
        (_, false) => s,
        (false, true) => s.with_cursor(0, true),
        (true, true) => {
            let next = (s.cursor + 1) % s.visible.len();
            s.with_cursor(next, true)
        }
    }
}

/// One key applied to the state.
#[must_use]
pub fn step(s: State, key: &Key) -> (State, Action) {
    match key {
        Key::CtrlC => (s, Action::Cancel),
        Key::Esc if s.list_focused => (s, Action::Cancel),
        Key::Esc if !s.query.is_empty() => (s.with_query(String::new()), Action::QueryChanged),
        Key::Esc if has_rows(&s) => (s.with_cursor(0, true), Action::None),
        Key::Esc => (s, Action::None),
        Key::Enter if !s.list_focused => {
            let focus = has_rows(&s);
            (if focus { s.with_cursor(0, true) } else { s }, Action::None)
        }
        Key::Enter => match s.current() {
            Some(i) => (s, Action::Pick(i)),
            None => (s, Action::None),
        },
        Key::Text(t) if t.starts_with(' ') && s.list_focused && has_rows(&s) => on_row(s, Action::Preview),
        Key::Text(t) => typed(s, t),
        Key::CtrlR => on_row(s, Action::Rename),
        Key::CtrlD => on_row(s, Action::Delete),
        Key::CtrlA => (s.with_scope_toggled(), Action::None),
        Key::CtrlF => (s, Action::ToggleDeep),
        Key::Backspace => match backspace(&s.query) {
            Some(q) => (s.with_query(q), Action::QueryChanged),
            None => (s, Action::None),
        },
        Key::Up => (up(s), Action::None),
        Key::Down => (down(s), Action::None),
        Key::PageUp | Key::PageDown | Key::Home | Key::End | Key::CtrlU => (s, Action::None),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod scroll_tests;
