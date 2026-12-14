use super::*;
use crate::picker::testkit::{Ev, Fake, NOW, two};
use serde_json::json;
use std::cell::RefCell;

fn now() -> i64 {
    NOW
}

fn report() -> Value {
    json!({"task_id": "id-g7h8i9", "title": "Orchard merge", "turns": 3, "task_path": "", "created_at": "1970-01-01T00:00:00Z"})
}

struct Run {
    state: State,
    fake: Fake,
    calls: Vec<Value>,
}

fn drive(script: Vec<Ev>, preview: &Result<Value, String>, confirm_fails: bool) -> Run {
    // no-mut: the fake records the writes
    let mut fake = Fake::new(script);
    let calls = RefCell::new(Vec::new());
    let rpc = |m: &str, p: &Value| -> Result<Value, Failure> {
        assert_eq!(m, "task.delete");
        calls.borrow_mut().push(p.clone());
        if p.get("confirm").is_some() {
            return if confirm_fails { Err("locked".into()) } else { Ok(json!({"title": "Orchard merge"})) };
        }
        preview.clone().map_err(Into::into)
    };
    let deps = Deps { now: &now, rpc: &rpc, color: false };
    let fallback = State::new("x", vec![], true);
    let state = delete_row(State::new("p", two(), true).with_cursor(1, true), 1, &mut fake, &deps).unwrap_or(fallback);
    let calls = calls.borrow().clone();
    Run { state, fake, calls }
}

fn confirm_calls(r: &Run) -> usize {
    r.calls.iter().filter(|c| c.get("confirm").is_some()).count()
}

#[test]
fn rule_1_y_and_capital_y_delete_after_a_screen_that_names_the_task() {
    for key in [&b"y"[..], &b"Y"[..]] {
        let typed: &'static [u8] = Box::leak(key.to_vec().into_boxed_slice());
        let r = drive(vec![Ev::Bytes(typed)], &Ok(report()), false);
        assert_eq!(r.calls, vec![json!({"selector": "id-g7h8i9"}), json!({"selector": "id-g7h8i9", "confirm": true})]);
        assert!(r.fake.text().contains("Delete g7h8i9  Orchard merge"));
        assert!(r.fake.text().contains("This cannot be undone."));
    }
}

#[test]
fn rule_1_every_byte_other_than_y_makes_no_confirm_call() {
    for b in 0..=255_u8 {
        let one: &'static [u8] = Box::leak(vec![b].into_boxed_slice());
        let r = drive(vec![Ev::Bytes(one)], &Ok(report()), false);
        let expected = usize::from(b == b'y' || b == b'Y');
        assert_eq!(confirm_calls(&r), expected, "byte {b}");
        assert_eq!(r.calls.len(), 1 + expected, "byte {b}");
    }
}

#[test]
fn rule_1_a_stop_a_read_error_and_the_end_of_input_make_no_confirm_call() {
    for script in [vec![Ev::Stop], vec![Ev::Fail], vec![], vec![Ev::Bytes(b"\x1b")], vec![Ev::Bytes(b"\x03")]] {
        assert_eq!(confirm_calls(&drive(script, &Ok(report()), false)), 0);
    }
}

#[test]
fn rule_1_a_chunk_with_more_than_one_key_makes_no_confirm_call() {
    for chunk in [&b"yy"[..], &b"yx"[..], &b"xy"[..], &b"y\r"[..]] {
        let typed: &'static [u8] = Box::leak(chunk.to_vec().into_boxed_slice());
        assert_eq!(confirm_calls(&drive(vec![Ev::Bytes(typed)], &Ok(report()), false)), 0, "{chunk:?}");
    }
}

#[test]
fn rule_2_a_working_task_is_refused_and_no_force_is_ever_sent() {
    // no-mut: the test marks the report busy
    let mut busy = report();
    busy["working"] = json!(true);
    let r = drive(vec![Ev::Bytes(b"x"), Ev::Bytes(b"y")], &Ok(busy), false);
    assert_eq!(r.calls.len(), 1);
    assert!(r.fake.text().contains("Claude is working in g7h8i9"));
    let ok = drive(vec![Ev::Bytes(b"y")], &Ok(report()), false);
    assert!(ok.calls.iter().all(|c| c.get("force").is_none()));
}

#[test]
fn rule_2_a_refused_confirmed_call_shows_the_reason_and_keeps_the_task() {
    let r = drive(vec![Ev::Bytes(b"y"), Ev::Bytes(b"k")], &Ok(report()), true);
    assert!(r.fake.text().contains("Could not delete g7h8i9: locked"));
    assert_eq!(r.state.tasks.len(), 2);
}

#[test]
fn b8_criterion_4_a_failed_preview_says_so_and_waits_for_a_key() {
    let r = drive(vec![Ev::Bytes(b"k")], &Err("boom".into()), false);
    let text = r.fake.text();
    assert!(text.contains("Could not check g7h8i9: boom"));
    assert!(text.contains("press any key to go back"));
    assert_eq!(r.calls.len(), 1);
    assert_eq!(r.state.tasks.len(), 2);
}

#[test]
fn rule_3_one_ctrl_d_deletes_only_the_row_under_the_cursor() {
    let r = drive(vec![Ev::Bytes(b"y")], &Ok(report()), false);
    assert!(r.calls.iter().all(|c| c["selector"] == "id-g7h8i9"));
    let ids: Vec<&str> = r.state.tasks.iter().map(|t| t.short_id.as_str()).collect();
    assert_eq!(ids, vec!["a1b2c3"]);
}

#[test]
fn rule_4_b8_criterion_6_the_row_leaves_and_the_cursor_stays_in_range() {
    let r = drive(vec![Ev::Bytes(b"y")], &Ok(report()), false);
    assert_eq!(r.state.visible, vec![0]);
    assert_eq!(r.state.cursor, 0);
    let only = State::new("p", vec![two().remove(0)], true).with_cursor(0, true).without_task(0);
    assert!(only.visible.is_empty());
    assert!(!only.list_focused);
    assert_eq!(only.cursor, 0);
}

#[test]
fn b8_criterion_1_the_summary_has_each_form() {
    let r = json!({"turns": 2, "task_path": "", "created_at": "1970-01-01T00:00:00Z"});
    assert_eq!(summary(&r, 7200), "2 turn(s) of history · no folder was ever created · started 2h ago");
    let kept = json!({"turns": 0, "task_path": "/x", "folder_exists": true, "live": true});
    assert_eq!(
        summary(&kept, 0),
        "0 turn(s) of history · its folder is kept · a live Claude session ends with the delete"
    );
}

#[test]
fn a_y_queued_before_the_confirm_screen_deletes_nothing() {
    let r = drive(vec![Ev::Queued(b"y")], &Ok(report()), false);
    assert_eq!((confirm_calls(&r), r.fake.discarded), (0, 1));
    assert!(r.fake.text().contains("This cannot be undone."));
}

#[test]
fn a_y_pressed_after_the_confirm_screen_deletes_even_with_an_old_y_queued() {
    let r = drive(vec![Ev::Queued(b"y"), Ev::Bytes(b"y")], &Ok(report()), false);
    assert_eq!((confirm_calls(&r), r.fake.discarded), (1, 1));
}
