//! The `search.*` methods (SPEC 72.7). They take no task lock. The query text is never logged.

use super::*;
use lobstah_core::search::{self, Hit, TaskHit, TaskKey};
use lobstah_tasks::{Queried, Search, SearchError};

#[derive(Deserialize)]
pub(super) struct QueryParams {
    query: String,
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    highlight: bool,
}

#[derive(Deserialize)]
pub(super) struct TasksParams {
    query: String,
    #[serde(default)]
    limit: Option<i64>,
}

fn failed(id: &str, e: &SearchError) -> Response {
    match e {
        SearchError::Invalid(text) => Response::fail(id, ErrorCode::InvalidRequest, text),
        SearchError::Internal => Response::fail(id, ErrorCode::Internal, "the search failed"),
    }
}

fn no_search(id: &str) -> Response {
    Response::fail(id, ErrorCode::Internal, "search is not available")
}

/// Parses params, then runs `f` on the search service.
fn run<T: DeserializeOwned>(
    state: &State,
    id: &str,
    params: &Value,
    f: impl FnOnce(&Search, T) -> Result<Value, SearchError>,
) -> Response {
    let Some(search) = state.search.as_ref() else { return no_search(id) };
    let params = if params.is_null() { json!({}) } else { params.clone() };
    match serde_json::from_value::<T>(params) {
        Err(e) => Response::fail(id, ErrorCode::InvalidRequest, &format!("invalid params: {e}")),
        Ok(p) => f(search, p).map_or_else(|e| failed(id, &e), |v| Response::ok(id, v)),
    }
}

/// The result fields every query result shares. A field that is empty is left out.
fn common(q: &Queried, hits: Vec<Value>) -> Value {
    let mut out = serde_json::Map::new(); // no-mut: filled field by field
    if !hits.is_empty() {
        out.insert("hits".to_owned(), Value::Array(hits));
    }
    if q.index_empty {
        out.insert("index_empty".to_owned(), json!(true));
    }
    if q.index_rows > 0 {
        out.insert("index_rows".to_owned(), json!(q.index_rows));
    }
    if !q.rebuilt_at.is_empty() {
        out.insert("rebuilt_at".to_owned(), json!(q.rebuilt_at));
    }
    if !q.sync_error.is_empty() {
        out.insert("sync_error".to_owned(), json!(q.sync_error));
    }
    Value::Object(out)
}

fn put(out: &mut Value, key: &str, text: &str) {
    if !text.is_empty() {
        out[key] = json!(text);
    }
}

fn hit_json(h: &Hit) -> Value {
    let mut out = json!({"kind": h.kind.as_str(), "title": h.title, "score": h.score}); // no-mut: optional fields follow
    put(&mut out, "path", &h.path);
    put(&mut out, "snippet", &h.snippet);
    put(&mut out, "stamp", &h.stamp);
    out
}

fn task_hit_json(h: &TaskHit) -> Value {
    let mut out = json!({"task_id": h.task_id, "kind": h.kind.as_str(), "score": h.score}); // no-mut: optional fields follow
    put(&mut out, "snippet", &h.snippet);
    put(&mut out, "stamp", &h.stamp);
    out
}

pub(super) fn reindex_response(state: &State, id: &str) -> Response {
    let Some(search) = state.search.as_ref() else { return no_search(id) };
    match search.reindex() {
        Ok(r) => Response::ok(
            id,
            json!({"rows": r.rows, "turns": r.turns, "documents": r.documents, "rebuilt_at": r.rebuilt_at}),
        ),
        Err(e) => failed(id, &e),
    }
}

pub(super) fn query_response(state: &State, id: &str, params: &Value) -> Response {
    run(state, id, params, |search, p: QueryParams| {
        let limit = search::effective_limit(p.limit, search::QUERY_LIMIT);
        let q = search.query(&p.query, limit, p.highlight)?;
        let hits = q.hits.iter().map(hit_json).collect();
        Ok(common(&q, hits))
    })
}

pub(super) fn tasks_response(state: &State, id: &str, params: &Value) -> Response {
    run(state, id, params, |search, p: TasksParams| {
        let limit = search::effective_limit(p.limit, search::TASKS_LIMIT);
        let q = search.query(&p.query, limit.saturating_mul(3).max(60), true)?;
        let tasks = &state.tasks;
        let list = tasks.list_tasks(true).map_err(|_| SearchError::Internal)?;
        let paths = tasks.task_paths().map_err(|_| SearchError::Internal)?;
        let keys: Vec<TaskKey<'_>> = list
            .iter()
            .map(|t| TaskKey {
                id: t.id.as_str(),
                folder: paths.iter().find(|(pid, _)| *pid == t.id).map(|(_, p)| p.as_str()),
            })
            .collect();
        let hits = search::map_tasks(&q.hits, &keys, limit).iter().map(task_hit_json).collect();
        Ok(common(&q, hits))
    })
}
