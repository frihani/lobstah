//! Ctrl-F deep search (B5). The query goes to `search.tasks` after a pause in typing. The call is synchronous:
//! the loop waits `DEBOUNCE` for a key, and when none comes it asks once. A key waits at most one call.

use std::time::Duration;

use serde_json::{Value, json};

use super::filter::in_scope;
use super::markdown::strip_controls;
use super::rename::one_line;
use super::run::Deps;
use super::state::{Deep, DeepRows, State};
use super::text::age;

/// How long typing must pause before the search (deepsearch.go:14).
pub(super) const DEBOUNCE: Duration = Duration::from_millis(150);
const LIMIT: u64 = 50;
const MARK_OPEN: char = '\u{E001}';
const MARK_CLOSE: char = '\u{E002}';

/// Controls and escape sequences out, the `\x01` and `\x02` match marks kept, one line.
pub(super) fn clean_snippet(raw: &str) -> String {
    let plain: String = raw
        .chars()
        .filter(|c| *c != MARK_OPEN && *c != MARK_CLOSE)
        .map(|c| match c {
            '\x01' => MARK_OPEN,
            '\x02' => MARK_CLOSE,
            c => c,
        })
        .collect();
    let line = strip_controls(&plain).replace(['\n', '\t'], " ");
    line.replace(MARK_OPEN, "\x01").replace(MARK_CLOSE, "\x02")
}

/// The note for a finished search: only a stale or missing index needs one (deepsearch.go:75).
pub(super) fn deep_status(index_empty: bool, sync_error: &str, rebuilt_age: Option<String>) -> String {
    match (index_empty, sync_error.is_empty(), rebuilt_age) {
        (true, false, _) => format!("no search index, and it could not be built: {sync_error}"),
        (true, true, _) => "no search index yet, run `lobstah find --reindex <words>` to build it".to_owned(),
        (false, false, Some(a)) => format!("index may be stale (last updated {a} ago): {sync_error}"),
        (false, false, None) => format!("index may be stale: {sync_error}"),
        (false, true, _) => String::new(),
    }
}

/// The note for a refused search (deepsearch.go:90).
pub(super) fn deep_error_status(msg: &str) -> String {
    const MARK: &str = " is not a valid search";
    match msg.find(MARK) {
        Some(i) => format!("not a valid search yet{}", msg.get(i + MARK.len()..).unwrap_or_default()),
        None => msg.to_owned(),
    }
}

/// The hits as rows, in hit order. A hit for a task that is gone or out of scope is dropped.
pub(super) fn deep_rows(state: &State, hits: &[Value]) -> DeepRows {
    let found: Vec<(usize, String)> = hits
        .iter()
        .filter_map(|h| {
            let id = h["task_id"].as_str()?;
            let at = state.tasks.iter().position(|t| t.id == id)?;
            let task = state.tasks.get(at)?;
            in_scope(&task.lifecycle, state.scope)
                .then(|| (at, clean_snippet(h["snippet"].as_str().unwrap_or_default())))
        })
        .collect();
    DeepRows { visible: found.iter().map(|f| f.0).collect(), snippets: found.into_iter().map(|f| f.1).collect() }
}

/// Ctrl-F: flips the mode with a clean view, cursor 0 and the focus on the input.
pub(super) fn toggle(state: State) -> State {
    let on = !state.deep.on;
    state.with_deep(Deep { on, ..Deep::default() }).with_cursor(0, false)
}

/// After a change of query, scope or mode: marks `searching` and says whether a search is due.
pub(super) fn arm(state: State) -> (State, bool) {
    let due = state.deep.on && !state.query.trim().is_empty();
    let deep = Deep { searching: due, ..state.deep.clone() };
    (state.with_deep(deep), due)
}

fn count_text(n: usize) -> String {
    match n {
        0 => "no matches".to_owned(),
        1 => "1 match".to_owned(),
        n => format!("{n} matches"),
    }
}

/// Asks the daemon once and returns the state with the answer. An error keeps the last rows and shows one line.
pub(super) fn search(state: State, deps: &Deps<'_>) -> State {
    let query = state.query.trim().to_owned();
    if !state.deep.on || query.is_empty() {
        let deep = Deep { searching: false, ..state.deep.clone() };
        return state.with_deep(deep);
    }
    let deep = match (deps.rpc)("search.tasks", &json!({"query": query, "limit": LIMIT})) {
        Err(e) => Deep { searching: false, status: deep_error_status(&one_line(&e)), ..state.deep.clone() },
        Ok(v) => answer(&state, &v, (deps.now)()),
    };
    state.with_deep(deep)
}

fn answer(state: &State, v: &Value, now: i64) -> Deep {
    let empty = v["index_empty"].as_bool() == Some(true);
    let sync_error = strip_controls(v["sync_error"].as_str().unwrap_or_default());
    let since = v["rebuilt_at"].as_str().and_then(crate::timefmt::epoch_secs).map(|t| age(t, now));
    let note = deep_status(empty, &sync_error, since);
    if empty {
        return Deep { on: true, searching: false, status: note, rows: None };
    }
    let rows = deep_rows(state, v["hits"].as_array().map_or(&[][..], Vec::as_slice));
    let status = if note.is_empty() { count_text(rows.visible.len()) } else { note };
    Deep { on: true, searching: false, status, rows: Some(rows) }
}

#[cfg(test)]
mod tests;
