//! The `links` phase: the `[[target]]` references in the task tree and the agent workspace. No model calls.
//!
//! It reads files and counts. The Rust build keeps no `doc_links` table, so it writes nothing.

use std::error::Error;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;

use super::age::plural;
use super::link_scan::{Graph, graph, targets};
use super::report::Finding;
use super::stale::Outcome;

type Failure = Box<dyn Error>;

/// The most bytes read from one document.
const DOC_BYTES: u64 = 8 * 1024 * 1024;

/// The names of the folders under `root` that are not hidden, sorted. Links are not followed.
fn folder_names(root: &Path) -> Result<Vec<String>, std::io::Error> {
    let mut names: Vec<String> = fs::read_dir(root)? // no-mut: sorted below
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.'))
        .collect();
    names.sort(); // no-mut: sort in place
    Ok(names)
}

fn read_doc(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new(); // no-mut: read_to_end needs &mut
    file.take(DOC_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The `*.md` documents directly inside `dir`, as `(path, text)`. A missing or unreadable folder gives none.
fn docs_in(dir: &Path) -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".md"))
        .filter_map(|e| read_doc(&e.path()).map(|text| (e.path().to_string_lossy().into_owned(), text)))
        .collect()
}

fn finding(target: &str, count: usize, sample: &str) -> Finding {
    Finding {
        title: target.to_owned(),
        detail: format!("referenced {count} {}, resolves nowhere", plural(count, "time", "times")),
        path: sample.to_owned(),
        ..Finding::default()
    }
}

fn summary(g: &Graph) -> String {
    format!("{} references across {} resolvable targets, {} dangling", g.links, g.targets, g.dangling)
}

/// Reads the sources and reports the graph. A dry run reads nothing.
///
/// # Errors
///
/// Fails when the tasks root exists but cannot be listed.
pub(super) fn links(tasks_root: Option<&Path>, agent_root: Option<&Path>, dry_run: bool) -> Result<Outcome, Failure> {
    if dry_run {
        return Ok(Outcome::skipped("would rebuild the link graph"));
    }
    let root = tasks_root.filter(|r| !r.as_os_str().is_empty());
    let names = match root.map(folder_names) {
        Some(Ok(names)) => names,
        Some(Err(e)) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
        _ => Vec::new(),
    };
    let folders: Vec<(String, String)> = root
        .map(|r| names.iter().map(|n| (n.clone(), r.join(n).to_string_lossy().into_owned())).collect())
        .unwrap_or_default();
    let task_docs = folders.iter().flat_map(|(_, path)| docs_in(Path::new(path)));
    let agent_docs = agent_root.into_iter().flat_map(|a| docs_in(a).into_iter().chain(docs_in(&a.join("memory"))));
    let docs: Vec<(String, String)> = task_docs.chain(agent_docs).collect();
    let g = graph(&docs, &targets(&folders));
    let findings = g.top.iter().map(|(t, n, p)| finding(t, *n, p)).collect();
    Ok(Outcome { summary: summary(&g), findings, skipped: false })
}
