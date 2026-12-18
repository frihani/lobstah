use serde_json::{Value, json};

use crate::maintain_cmd::report::{PhaseResult, write_phase};
use crate::maintain_cmd::stale::stale;
use crate::output::sink::Sink;

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;
const THREE_WEEKS: i64 = 21 * DAY;

fn stamp(secs: i64) -> String {
    crate::timefmt::rfc3339(secs)
}

fn task(title: &str, short: &str, age_days: i64) -> Value {
    json!({
        "id": format!("id-{short}"),
        "short_id": short,
        "title": title,
        "lifecycle": "open",
        "task_path": format!("/t/{title}"),
        "updated_at": stamp(NOW - age_days * DAY),
    })
}

fn listed(tasks: &[Value]) -> Value {
    json!({"tasks": tasks})
}

#[test]
fn one_old_task_and_one_fresh_task_give_one_finding_and_the_summary() {
    let got = stale(&listed(&[task("Old", "a1", 30), task("Fresh", "b2", 1)]), NOW, THREE_WEEKS);
    assert_eq!(got.summary, "1 open task idle longer than 3 weeks");
    assert_eq!(got.findings.len(), 1);
    let f = &got.findings[0];
    assert_eq!(
        (f.title.as_str(), f.short_id.as_str(), f.task_id.as_str(), f.path.as_str(), f.starred),
        ("Old", "a1", "id-a1", "/t/Old", false)
    );
    assert_eq!(f.detail, "open, last active 4 weeks");
}

#[test]
fn nothing_idle_gives_the_none_summary_and_two_give_the_plural() {
    let none = stale(&listed(&[task("Fresh", "b2", 1)]), NOW, THREE_WEEKS);
    assert_eq!((none.summary.as_str(), none.findings.len()), ("no open task has been idle longer than 3 weeks", 0));
    let two = stale(&listed(&[task("A", "a", 40), task("B", "b", 50)]), NOW, THREE_WEEKS);
    assert_eq!(two.summary, "2 open tasks idle longer than 3 weeks");
    assert_eq!(stale(&json!({}), NOW, THREE_WEEKS).summary, "no open task has been idle longer than 3 weeks");
}

#[test]
fn a_task_exactly_at_the_threshold_is_idle_and_one_second_newer_is_not() {
    let at = json!({"id": "i", "title": "T", "updated_at": stamp(NOW - THREE_WEEKS)});
    let newer = json!({"id": "i", "title": "T", "updated_at": stamp(NOW - THREE_WEEKS + 1)});
    assert_eq!(stale(&listed(&[at]), NOW, THREE_WEEKS).findings.len(), 1);
    assert_eq!(stale(&listed(&[newer]), NOW, THREE_WEEKS).findings.len(), 0);
}

#[test]
fn the_lifecycle_is_lowercased_and_a_task_with_no_readable_time_is_left_out() {
    let mut archived = task("Z", "z", 30); // no-mut: one field is changed
    archived["lifecycle"] = json!("ARCHIVED");
    let no_time = json!({"id": "x", "title": "No time", "updated_at": "garbage"});
    let got = stale(&listed(&[archived, no_time]), NOW, THREE_WEEKS);
    assert_eq!(got.findings.len(), 1);
    assert!(got.findings[0].detail.starts_with("archived, last active"));
}

#[test]
fn starred_tasks_sort_first_then_by_title_and_print_with_a_star() {
    let mut star = task("Zed", "z1", 30); // no-mut: the star is set
    star["starred"] = json!(true);
    let mut star_at = task("Yak", "y1", 30); // no-mut: the star is set
    star_at["starred_at"] = json!("2027-01-01T00:00:00Z");
    let got = stale(&listed(&[task("Alpha", "a1", 30), star, task("Beta", "b1", 30), star_at]), NOW, THREE_WEEKS);
    let titles: Vec<&str> = got.findings.iter().map(|f| f.title.as_str()).collect();
    assert_eq!(titles, ["Yak", "Zed", "Alpha", "Beta"]);
    let phase = PhaseResult {
        name: "stale",
        outcome: "ok",
        duration: "0s".to_owned(),
        summary: got.summary,
        findings: got.findings,
        error: String::new(),
    };
    let sink = Sink::default();
    write_phase(&mut &sink, &phase).unwrap();
    let text = sink.text();
    assert!(text.contains("\n* y1         Yak\n    open, last active 4 weeks\n* z1         Zed\n"), "{text}");
    assert!(text.contains("\n  a1         Alpha\n"), "{text}");
    assert!(
        phase.findings[0].to_json()["starred"] == json!(true) && phase.findings[2].to_json().get("starred").is_none()
    );
}
