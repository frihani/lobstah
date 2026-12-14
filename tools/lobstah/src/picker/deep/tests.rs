use super::*;
use crate::picker::render::render;
use crate::picker::run::{Failure, run};
use crate::picker::testkit::{Ev, Fake, NOW, two};
use serde_json::json;
use std::cell::RefCell;

fn now() -> i64 {
    NOW
}

fn answer_json() -> Value {
    json!({"hits": [
        {"task_id": "id-g7h8i9", "kind": "turn", "score": 2.0, "snippet": "see \x01hit\x02 \x1b[2J\x1b]0;x\x07here"},
        {"task_id": "id-a1b2c3", "kind": "doc", "score": 1.0, "snippet": "\x01hit\x02"},
        {"task_id": "id-gone", "kind": "doc", "score": 0.5, "snippet": "x"}]})
}

fn deep_state(query: &str) -> State {
    State::new("p", two(), true).with_query(query.to_owned()).with_deep(Deep { on: true, ..Deep::default() })
}

fn with_rpc<R>(reply: &Result<Value, String>, f: impl FnOnce(&Deps<'_>) -> R) -> (R, Vec<(String, Value)>) {
    let calls = RefCell::new(Vec::new());
    let rpc = |m: &str, p: &Value| -> Result<Value, Failure> {
        calls.borrow_mut().push((m.to_owned(), p.clone()));
        reply.clone().map_err(Into::into)
    };
    let deps = Deps { now: &now, rpc: &rpc, color: false };
    let out = f(&deps);
    let seen = calls.borrow().clone();
    (out, seen)
}

#[test]
fn strip_test_snippets_lose_controls_and_escapes_but_keep_the_marks() {
    let clean = clean_snippet("a\x1b[2Jb\x1b]0;x\x07c\x01hit\x02\nd\u{E001}");
    assert_eq!(clean, "abc\x01hit\x02 d");
}

#[test]
fn deep_status_gives_each_text() {
    assert_eq!(deep_status(true, "disk full", None), "no search index, and it could not be built: disk full");
    assert_eq!(deep_status(true, "", None), "no search index yet, run `lobstah find --reindex <words>` to build it");
    assert_eq!(
        deep_status(false, "disk full", Some("3h".into())),
        "index may be stale (last updated 3h ago): disk full"
    );
    assert_eq!(deep_status(false, "disk full", None), "index may be stale: disk full");
    assert_eq!(deep_status(false, "", None), "");
}

#[test]
fn a_refused_search_status_begins_not_a_valid_search_yet() {
    assert!(deep_error_status("x is not a valid search: y").starts_with("not a valid search yet"));
    assert_eq!(deep_error_status("daemon down"), "daemon down");
}

#[test]
fn rows_keep_hit_order_and_drop_gone_and_out_of_scope_tasks() {
    // no-mut: the test edits the task list
    let mut tasks = two();
    if let Some(t) = tasks.get_mut(0) {
        t.lifecycle = "done".to_owned();
    }
    let state = State::new("p", tasks, true);
    let rows = deep_rows(&state, answer_json()["hits"].as_array().map_or(&[][..], Vec::as_slice));
    assert_eq!(rows.visible, vec![1]);
    assert_eq!(rows.snippets, vec!["see \x01hit\x02 here".to_owned()]);
}

#[test]
fn the_request_params_are_the_query_and_the_limit_of_50() {
    let (_, calls) = with_rpc(&Ok(answer_json()), |d| search(deep_state("  ab "), d));
    assert_eq!(calls, vec![("search.tasks".to_owned(), json!({"query": "ab", "limit": 50}))]);
}

#[test]
fn an_answer_shows_the_tasks_in_hit_order_with_a_match_count() {
    let (state, _) = with_rpc(&Ok(answer_json()), |d| search(deep_state("ab"), d));
    assert_eq!(state.visible, vec![1, 0]);
    assert_eq!(state.deep.status, "2 matches");
    assert!(!state.deep.searching);
    let frame = render(&state, (80, 24), false, NOW);
    assert!(frame.contains("g7h8i9 · see"));
    assert!(frame.contains("2 matches"));
    assert!(!frame.contains('\x01') && !frame.contains('\x02') && !frame.contains("\x1b[2J\x1b]0"));
}

#[test]
fn no_hits_say_no_matches() {
    let (state, _) = with_rpc(&Ok(json!({})), |d| search(deep_state("ab"), d));
    assert_eq!(state.deep.status, "no matches");
    assert!(state.visible.is_empty());
}

#[test]
fn an_empty_index_falls_back_to_the_title_filter_and_says_how_to_build_it() {
    let (state, _) = with_rpc(&Ok(json!({"index_empty": true})), |d| search(deep_state("orchard"), d));
    assert!(state.deep.rows.is_none());
    assert!(state.deep.status.contains("lobstah find --reindex"));
    assert_eq!(state.visible, vec![1]);
}

#[test]
fn an_error_keeps_the_last_rows_and_shows_one_line() {
    let before = with_rpc(&Ok(answer_json()), |d| search(deep_state("ab"), d)).0;
    let (after, _) = with_rpc(&Err("daemon down".into()), |d| search(before.clone(), d));
    assert_eq!(after.visible, before.visible);
    assert_eq!(after.deep.status, "daemon down");
}

#[test]
fn a_blank_query_makes_no_call() {
    let (_, calls) = with_rpc(&Ok(answer_json()), |d| search(deep_state("  "), d));
    assert!(calls.is_empty());
}

#[test]
fn leaving_deep_mode_restores_the_title_filter() {
    let (deep, _) = with_rpc(&Ok(answer_json()), |d| search(deep_state("orchard"), d));
    let back = toggle(deep);
    assert!(!back.deep.on);
    assert_eq!(back.visible, vec![1]);
    assert!(!back.list_focused);
}

fn loop_calls(script: Vec<Ev>) -> (Vec<(String, Value)>, String) {
    // no-mut: the fake records the writes
    let mut fake = Fake::new(script);
    let (_, calls) = with_rpc(&Ok(answer_json()), |d| run(&mut fake, State::new("p", two(), true), d));
    (calls, fake.text())
}

#[test]
fn b5_criterion_4_two_keys_inside_the_pause_make_one_search() {
    let (calls, text) = loop_calls(vec![Ev::Bytes(b"\x06"), Ev::Bytes(b"a"), Ev::Bytes(b"b"), Ev::Stop]);
    assert_eq!(calls, vec![("search.tasks".to_owned(), json!({"query": "ab", "limit": 50}))]);
    assert!(text.contains("searching..."));
    assert!(text.contains("2 matches"));
}

#[test]
fn ctrl_f_with_no_query_makes_no_call_and_a_second_press_leaves_deep_mode() {
    let (calls, text) = loop_calls(vec![Ev::Bytes(b"\x06"), Ev::Bytes(b"\x06"), Ev::Stop]);
    assert!(calls.is_empty());
    assert!(text.contains("deep"));
}
