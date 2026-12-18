use serde_json::{Value, json};

use super::*;
use crate::picker::testkit::{Ev, Fake, NOW, two};

fn now() -> i64 {
    NOW
}

fn fixed(reply: Value) -> impl Fn(&str, &Value) -> Result<Value, Failure> {
    move |m, args| {
        assert_eq!(m, "task.history");
        assert_eq!(args["pane"], json!(true));
        Ok(reply.clone())
    }
}

fn good() -> impl Fn(&str, &Value) -> Result<Value, Failure> {
    fixed(json!({"turns":[{"started_at":"2026-12-13T15:04:05Z","prompt":"hello","reply":"world","failed":false}],
        "truncated": true, "pane": "evil\x1b]0;x\x07\x1b[2Jtext\rmore"}))
}

fn bad(_: &str, _: &Value) -> Result<Value, Failure> {
    Err("daemon down".into())
}

fn drive(rpc: &dyn Fn(&str, &Value) -> Result<Value, Failure>, script: Vec<Ev>) -> (Option<usize>, Fake) {
    // no-mut: the fake records the writes
    let mut fake = Fake::new(script);
    let deps = Deps { now: &now, rpc, color: false };
    let got = run(&mut fake, State::new("P", two(), true), &deps).unwrap_or(None);
    (got, fake)
}

#[test]
fn open_then_esc_returns_to_the_list_and_a_second_esc_cancels() {
    let (got, fake) = drive(&good(), vec![Ev::Bytes(b" "), Ev::Bytes(b"\x1b"), Ev::Stop, Ev::Bytes(b"\x1b")]);
    assert_eq!(got, None);
    let t = fake.text();
    assert!(t.contains("world") && t.contains("(older turns not shown)") && t.contains("hello"));
    assert!(t.contains("\x1b[2J"));
}

#[test]
fn space_closes_the_preview_and_ctrl_c_goes_back_to_the_list() {
    let (got, _) = drive(&good(), vec![Ev::Bytes(b" "), Ev::Bytes(b" "), Ev::Bytes(b"\r")]);
    assert_eq!(got, Some(0));
    let (got, _) = drive(&good(), vec![Ev::Bytes(b" "), Ev::Bytes(&[3]), Ev::Bytes(b"\r")]);
    assert_eq!(got, Some(0));
}

#[test]
fn enter_in_the_preview_resumes_that_task() {
    let (got, _) = drive(&good(), vec![Ev::Bytes(b"\x1b[B"), Ev::Bytes(b" "), Ev::Bytes(b"\r")]);
    assert_eq!(got, Some(1));
}

#[test]
fn rpc_error_shows_one_line_and_keeps_the_picker() {
    let (got, fake) = drive(&bad, vec![Ev::Bytes(b" "), Ev::Bytes(b"\x1b"), Ev::Stop, Ev::Bytes(b"\r")]);
    assert_eq!(got, Some(0));
    assert!(fake.text().contains("could not load the history: daemon down"));
}

#[test]
fn empty_history_shows_a_clear_message() {
    let (_, fake) = drive(&fixed(json!({"turns": []})), vec![Ev::Bytes(b" "), Ev::Bytes(b"\x1b")]);
    assert!(fake.text().contains("No history for this task yet."));
}

#[test]
fn stored_escape_sequences_never_reach_the_terminal() {
    let (_, fake) = drive(&good(), vec![Ev::Bytes(b" "), Ev::Bytes(b"\x1b")]);
    let t = fake.text();
    assert!(t.contains("eviltextmore"));
    let shown: String = fake.writes.iter().map(|w| String::from_utf8_lossy(w)).filter(|w| w.contains("evil")).collect();
    assert!(!shown.is_empty());
    assert!(!shown.contains("\x1b]0;") && !shown.contains('\r') && !shown.contains('\x07'));
    let frames: String = fake.writes.iter().skip(2).map(|w| String::from_utf8_lossy(w).into_owned()).collect();
    assert_eq!(frames.matches("\x1b[2J").count(), 1, "only the close clears the screen");
}

#[test]
fn a_resize_redraws_the_preview_at_the_new_size() {
    let (_, fake) = drive(&good(), vec![Ev::Bytes(b" "), Ev::Resize, Ev::Bytes(b"\x1b")]);
    let t = fake.text();
    assert!(t.contains("\x1b[30;1H"), "a 100x30 frame has row 30");
}
