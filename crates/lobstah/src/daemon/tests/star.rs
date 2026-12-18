//! `starred_at` in the task view of `task.get` and `task.list`.

use super::*;

#[test]
fn the_view_carries_starred_at_and_null_when_not_starred() {
    let s = state_with(&["alpha", "beta"]);
    s.tasks.set_starred("alpha", true, "2031-01-01T00:00:00Z").unwrap();
    let list = ask(&s, "task.list", &json!({})).result.unwrap();
    let tasks = list["tasks"].as_array().unwrap();
    let find = |title: &str| tasks.iter().find(|t| t["title"] == title).unwrap().clone();
    assert_eq!(find("alpha")["starred_at"], "2031-01-01T00:00:00Z");
    assert!(find("beta")["starred_at"].is_null());
    assert!(find("beta").as_object().unwrap().contains_key("starred_at"));
    let got = ask(&s, "task.get", &json!({"selector": "alpha"})).result.unwrap();
    assert_eq!(got["task"]["starred_at"], "2031-01-01T00:00:00Z");
    s.tasks.set_starred("alpha", false, "2031-01-02T00:00:00Z").unwrap();
    let got = ask(&s, "task.get", &json!({"selector": "alpha"})).result.unwrap();
    assert!(got["task"]["starred_at"].is_null());
}
