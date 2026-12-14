//! The "Earlier work that matches this" block of a `UserPromptSubmit` hook (A1), as the Go build does.
//!
//! The budget is a checked deadline: it is read before each store call and once at the end. A running
//! query is not cancelled, so the worst case is the budget plus one store call. No call refreshes the index,
//! and none waits for a refresh: a running refresh gives no block at once. One store call can still wait up to
//! the 5000 ms busy timeout of `search_db.rs` when another process holds the index file. Any failure gives no block.
//! Nothing about the prompt or the hits is logged.

use lobstah_core::pointers::{self, BUDGET_MS, Candidate, SEARCH_LIMIT};
use lobstah_tasks::Search;

#[cfg(test)]
#[path = "hook_pointers_tests.rs"]
pub(crate) mod tests;

/// The block for one prompt, or `None`. `elapsed_ms` is the time since the resolver started.
pub fn resolve(
    prompt: &str,
    task_path: &str,
    search: Option<&Search>,
    enabled: bool,
    elapsed_ms: &dyn Fn() -> u64,
) -> Option<String> {
    if !enabled {
        return None;
    }
    let search = search?;
    let within = || elapsed_ms() <= BUDGET_MS;
    let mut counted: Vec<(String, u64)> = Vec::new(); // no-mut: filled term by term
    for term in pointers::usable_terms(prompt)? {
        if !within() {
            return None;
        }
        if let Ok(rows) = search.term_rows(&term) {
            counted.push((term, rows));
        }
    }
    if !within() {
        return None;
    }
    let size = search.index_rows().ok()?;
    let picked = pointers::distinctive(&counted, size)?;
    if !within() {
        return None;
    }
    let found = search.query_cached(&pointers::query(&picked), SEARCH_LIMIT, false).ok()?;
    if found.index_empty {
        return None;
    }
    let hits: Vec<Candidate<'_>> =
        found.hits.iter().map(|h| Candidate { kind: h.kind, title: &h.title, path: &h.path }).collect();
    let block = pointers::block(&hits, task_path)?;
    within().then_some(block)
}

/// The block with the real clock, started now.
pub fn resolve_now(prompt: &str, task_path: &str, search: Option<&Search>, enabled: bool) -> Option<String> {
    let start = std::time::Instant::now();
    resolve(prompt, task_path, search, enabled, &|| u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX))
}
