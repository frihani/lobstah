use super::*;
use crate::picker::testkit::{Ev, Fake, NOW, two};
use serde_json::{Value, json};
use std::cell::RefCell;

type Calls = RefCell<Vec<(String, Value)>>;

fn now() -> i64 {
    NOW
}

fn drive(script: Vec<Ev>, fail: Option<&str>) -> (State, Fake, Vec<(String, Value)>) {
    // no-mut: the fake records the writes
    let mut fake = Fake::new(script);
    let calls: Calls = RefCell::new(Vec::new());
    let rpc = |m: &str, p: &Value| -> Result<Value, Failure> {
        calls.borrow_mut().push((m.to_owned(), p.clone()));
        match fail {
            Some(m) => Err(m.into()),
            None => Ok(json!({"title": "Orchard merge 2"})),
        }
    };
    let deps = Deps { now: &now, rpc: &rpc, color: false };
    let state =
        rename_row(State::new("p", two(), true), 1, &mut fake, &deps).unwrap_or_else(|_| State::new("x", vec![], true));
    let seen = calls.borrow().clone();
    (state, fake, seen)
}

#[test]
fn b8_criterion_2_the_screen_shows_the_id_help_and_the_title() {
    let (_, fake, _) = drive(vec![Ev::Bytes(b"\x1b")], None);
    let text = fake.text();
    assert!(text.contains("Rename g7h8i9"));
    assert!(text.contains("enter: save · esc: cancel"));
    assert!(text.contains("> Orchard merge"));
}

#[test]
fn enter_sends_the_new_title_and_the_list_shows_it() {
    let (state, _, calls) = drive(vec![Ev::Bytes(b" 2"), Ev::Bytes(b"\r")], None);
    assert_eq!(calls, vec![("task.rename".to_owned(), json!({"selector": "id-g7h8i9", "title": "Orchard merge 2"}))]);
    assert_eq!(state.tasks.get(1).map(|t| t.title.as_str()), Some("Orchard merge 2"));
}

#[test]
fn b8_criterion_3_an_unchanged_title_makes_no_call() {
    assert!(drive(vec![Ev::Bytes(b"\r")], None).2.is_empty());
}

#[test]
fn b8_criterion_3_a_blank_title_makes_no_call() {
    let wipe: &'static [u8] = b"\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f\x7f";
    assert!(drive(vec![Ev::Bytes(wipe), Ev::Bytes(b"\r")], None).2.is_empty());
}

#[test]
fn esc_and_ctrl_c_make_no_call_and_keep_the_title() {
    for key in [&b"\x1b"[..], &b"\x03"[..]] {
        let typed: &'static [u8] = Box::leak(key.to_vec().into_boxed_slice());
        let (state, _, calls) = drive(vec![Ev::Bytes(b"zz"), Ev::Bytes(typed)], None);
        assert!(calls.is_empty());
        assert_eq!(state.tasks.get(1).map(|t| t.title.as_str()), Some("Orchard merge"));
    }
}

#[test]
fn an_error_shows_one_line_and_keeps_the_edit_open() {
    let (state, fake, calls) =
        drive(vec![Ev::Bytes(b"x"), Ev::Bytes(b"\r"), Ev::Bytes(b"\x1b")], Some("title refused\nsecond line"));
    assert_eq!(calls.len(), 1);
    assert!(fake.text().contains("title refused"));
    assert!(!fake.text().contains("second line"));
    assert_eq!(state.tasks.get(1).map(|t| t.title.as_str()), Some("Orchard merge"));
}
