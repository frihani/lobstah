//! The `done` flag of `task.list`.

use super::*;

fn titles(params: &Value) -> Vec<String> {
    let s = state_with(&["open", "fin", "arch"]);
    for (title, method) in [("fin", "task.complete"), ("arch", "task.archive")] {
        let r = ask(&s, method, &json!({"selector": title, "force": true}));
        assert!(r.error.is_none(), "{r:?}");
    }
    let listed = ask(&s, "task.list", params).result.unwrap_or(Value::Null);
    let mut out: Vec<String> = listed["tasks"] // no-mut: sorted below
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|t| t["title"].as_str().unwrap_or("").to_owned())
        .collect();
    out.sort();
    out
}

#[test]
fn default_lists_open_only() {
    assert_eq!(titles(&json!({"all": false, "done": false})).len(), 1);
}

#[test]
fn all_lists_every_task() {
    assert_eq!(titles(&json!({"all": true, "done": false})).len(), 3);
}

#[test]
fn done_alone_lists_done_and_archived() {
    let got = titles(&json!({"all": false, "done": true}));
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(!got.iter().any(|t| t.contains("open")), "{got:?}");
}

#[test]
fn all_wins_when_both_are_set() {
    assert_eq!(titles(&json!({"all": true, "done": true})).len(), 3);
}

#[test]
fn an_absent_done_means_false() {
    let s = state_with(&["open"]);
    let r = ask(&s, "task.list", &json!({"all": true})).result.unwrap_or(Value::Null);
    assert_eq!(r["tasks"].as_array().map(Vec::len), Some(1));
}
