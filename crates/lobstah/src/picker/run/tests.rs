use super::*;
use crate::picker::render::render;
use crate::picker::testkit::{Ev, Fake, NOW, two};
use crate::picker::tty::RESTORE;

fn rpc(_: &str, _: &Value) -> Result<Value, Failure> {
    Err("no daemon in this test".into())
}

fn now() -> i64 {
    NOW
}

fn drive(script: Vec<Ev>, state: State) -> (Result<Option<usize>, Failure>, Fake) {
    // no-mut: the fake records what the loop does
    let mut fake = Fake::new(script);
    let deps = Deps { now: &now, rpc: &rpc, color: false };
    let got = run(&mut fake, state, &deps);
    (got, fake)
}

fn start() -> State {
    State::new("Attach to which task?", two(), true)
}

fn picked(script: Vec<Ev>) -> Option<usize> {
    drive(script, start()).0.unwrap_or(None)
}

#[test]
fn enter_picks_the_first_row() {
    assert_eq!(picked(vec![Ev::Bytes(b"\r")]), Some(0));
}

#[test]
fn down_then_enter_picks_the_second_row() {
    assert_eq!(picked(vec![Ev::Bytes(b"\x1b[B\r")]), Some(1));
}

#[test]
fn a_typed_filter_then_two_enters_picks_the_match() {
    let script = vec![Ev::Bytes(b"orchard"), Ev::Bytes(b"\r"), Ev::Bytes(b"\r")];
    assert_eq!(picked(script), Some(1));
}

#[test]
fn b2_criterion_8_esc_in_list_focus_cancels() {
    assert_eq!(picked(vec![Ev::Bytes(b"\x1b")]), None);
}

#[test]
fn b2_criterion_8_enter_in_input_focus_moves_focus_and_does_not_pick() {
    let script = vec![Ev::Bytes(b"\r"), Ev::Bytes(b"\x03")];
    let (got, fake) = drive(script, State::new("P", two(), true).with_query("a".into()));
    assert!(matches!(got, Ok(None)));
    assert!(fake.text().contains("Ctrl+A all"), "the list took the focus: {:?}", fake.text());
}

#[test]
fn ctrl_c_cancels() {
    assert_eq!(picked(vec![Ev::Bytes(b"\x03")]), None);
}

#[test]
fn a_stop_signal_cancels_and_restores() {
    let (got, fake) = drive(vec![Ev::Stop], start());
    assert!(matches!(got, Ok(None)));
    assert!(fake.text().ends_with(RESTORE) && fake.restored == 1);
}

#[test]
fn a_split_arrow_moves_the_cursor_and_is_not_esc() {
    assert_eq!(picked(vec![Ev::Bytes(b"\x1b["), Ev::Bytes(b"B"), Ev::Bytes(b"\r")]), Some(1));
}

#[test]
fn a_resize_redraws_at_the_new_size() {
    let (got, fake) = drive(vec![Ev::Resize, Ev::Bytes(b"\r")], start());
    assert_eq!(got.ok().flatten(), Some(0));
    let frames: Vec<String> = fake.writes.iter().map(|w| String::from_utf8_lossy(w).into_owned()).collect();
    assert_eq!(frames.get(2), Some(&render(&start(), (100, 30), false, NOW)));
}

#[test]
fn the_first_frame_is_the_render_of_the_start_state() {
    let (_, fake) = drive(vec![Ev::Bytes(b"\x03")], start());
    assert_eq!(
        fake.writes.get(1).map(|w| String::from_utf8_lossy(w).into_owned()),
        Some(render(&start(), (80, 24), false, NOW))
    );
}

#[test]
fn the_terminal_is_restored_on_every_path() {
    let scripts = [vec![Ev::Bytes(b"\r")], vec![Ev::Bytes(b"\x03")], vec![Ev::Stop], vec![Ev::Fail]];
    for script in scripts {
        let (_, fake) = drive(script, start());
        assert!(fake.text().ends_with(RESTORE) && fake.restored == 1, "{:?}", fake.text());
    }
}

#[test]
fn a_read_error_is_returned_after_the_restore() {
    let (got, fake) = drive(vec![Ev::Fail], start());
    assert!(got.is_err());
    assert!(fake.text().ends_with(RESTORE));
}

#[test]
fn a_failed_raw_mode_draws_nothing_and_says_so() {
    // no-mut: the fake records what the loop does
    let mut fake = Fake::new(Vec::new());
    fake.fail_enter = true;
    let deps = Deps { now: &now, rpc: &rpc, color: false };
    let got = run(&mut fake, start(), &deps);
    assert!(got.is_err_and(|e| e.is::<RawFailed>()));
    assert!(fake.writes.is_empty() && fake.restored == 0);
}

#[test]
fn an_empty_list_shows_the_status_and_picks_nothing() {
    let (got, fake) = drive(vec![Ev::Bytes(b"\r"), Ev::Bytes(b"\x03")], State::new("P", Vec::new(), true));
    assert!(matches!(got, Ok(None)));
    assert!(fake.text().contains(" no matches"), "{:?}", fake.text());
}

#[test]
fn deep_mode_on_and_off_keeps_the_picker_open() {
    // Ctrl-F twice leaves deep mode. The first Enter moves focus to the list, the second picks.
    let script = vec![Ev::Bytes(b"\x06"), Ev::Bytes(b"\x06"), Ev::Bytes(b"\r"), Ev::Bytes(b"\r")];
    assert_eq!(picked(script), Some(0));
}
