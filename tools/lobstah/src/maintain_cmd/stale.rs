//! The `stale` phase: open tasks that have not moved for a while. Read-only: it archives and renames nothing.

use serde_json::Value;

use super::age::human_age;
use super::report::{Finding, counted};
use crate::timefmt;

/// What a phase returns before the runner adds its name, outcome and time.
pub(super) struct Outcome {
    pub summary: String,
    pub findings: Vec<Finding>,
    pub skipped: bool,
}

impl Outcome {
    pub(super) fn skipped(summary: &str) -> Self {
        Self { summary: summary.to_owned(), findings: Vec::new(), skipped: true }
    }
}

fn text<'a>(task: &'a Value, key: &str) -> &'a str {
    task[key].as_str().unwrap_or_default()
}

/// A task a person starred. The daemon sends `starred: true` or a non-null `starred_at`.
fn is_starred(task: &Value) -> bool {
    task["starred"].as_bool().unwrap_or(false) || task["starred_at"].as_str().is_some_and(|s| !s.is_empty())
}

fn finding(task: &Value, now: i64, updated: i64) -> Finding {
    Finding {
        task_id: text(task, "id").to_owned(),
        short_id: text(task, "short_id").to_owned(),
        title: text(task, "title").to_owned(),
        detail: format!("{}, last active {}", text(task, "lifecycle").to_lowercase(), human_age(now - updated)),
        path: text(task, "task_path").to_owned(),
        starred: is_starred(task),
    }
}

/// Keeps the tasks whose last activity is on or before `now - threshold`. Starred ones lead, then by title.
/// A task with no readable `updated_at` is left out, since its idle time is unknown.
pub(super) fn stale(list: &Value, now: i64, threshold: i64) -> Outcome {
    let cutoff = now - threshold;
    // Deviation: uses `updated_at`; the Rust daemon's task view has no `last_activity_at`.
    // no-mut: sorted below
    let mut found: Vec<Finding> = list["tasks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|t| {
            let updated = timefmt::epoch_secs(text(t, "updated_at"))?;
            (updated <= cutoff).then(|| finding(t, now, updated))
        })
        .collect();
    found.sort_by(|a, b| b.starred.cmp(&a.starred).then_with(|| a.title.cmp(&b.title))); // no-mut: stable sort in place
    let age = human_age(threshold);
    let summary = if found.is_empty() {
        format!("no open task has been idle longer than {age}")
    } else {
        format!("{} idle longer than {age}", counted(found.len(), "open task", "open tasks"))
    };
    Outcome { summary, findings: found, skipped: false }
}
