//! Reads the agent workspace files for the session-start snapshot (SPEC 21). Reading is the only effect.
//!
//! A name never leaves the workspace root: a `..` part, an absolute name or a link that points
//! outside the root reads as a missing file. The text of a file is never printed or logged here.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use lobstah_core::agent::{self, Wanted};
use lobstah_core::config::Agent;

/// The variable that overrides the workspace folder.
pub const WORKSPACE_ENV: &str = "LOBSTAH_AGENT_WORKSPACE";

/// A character takes at most four bytes. The margin covers a cut inside the last character.
const BYTES_PER_CHAR: usize = 4;
const MARGIN: usize = 16;

/// Expands a leading `~` and drops `.` parts and a trailing slash. `None` when `~` needs a missing home.
fn expand(value: &str, home: Option<&str>) -> Option<PathBuf> {
    let full = match (value, home) {
        ("~", Some(h)) => PathBuf::from(h),
        (v, Some(h)) if v.starts_with("~/") => Path::new(h).join(&v[2..]),
        (v, None) if v == "~" || v.starts_with("~/") => return None,
        (v, _) => PathBuf::from(v),
    };
    Some(full.components().filter(|c| *c != Component::CurDir).collect())
}

/// The workspace folder, as the Go build picks it: the environment value, then `agent.workspace`,
/// then `<config dir>/workspace`. An empty value counts as unset.
pub fn workspace_root(config: &Agent, env: Option<&str>, home: Option<&str>, config_dir: &Path) -> Option<PathBuf> {
    let set = env.filter(|v| !v.is_empty()).or(config.workspace.as_deref().filter(|v| !v.is_empty()));
    match set {
        Some(v) => expand(v, home),
        None => Some(config_dir.join("workspace")),
    }
}

/// The text of one file under `root`, at most `limit_bytes` of it. `None` for a missing file, a file
/// that is not a regular file, or a path that leaves the root.
fn read_one(root: &Path, name: &str, limit_bytes: usize) -> Option<String> {
    let rel = Path::new(name);
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let base = root.canonicalize().ok()?;
    let path = base.join(rel).canonicalize().ok()?;
    if !path.starts_with(&base) || !path.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new(); // no-mut: read_to_end fills it
    let cap = u64::try_from(limit_bytes).ok()?;
    File::open(path).ok()?.take(cap).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Reads the files the snapshot may use, as `(name, text)` pairs in the order of [`agent::wanted`].
/// A missing file is left out. `days` are the local day stamps, today first.
pub fn read_files(config: &Agent, root: &Path, days: &[String]) -> Vec<(String, String)> {
    agent::wanted(config, days)
        .into_iter()
        .filter_map(|Wanted { name, limit }| {
            let bytes = limit.saturating_mul(BYTES_PER_CHAR).saturating_add(MARGIN);
            read_one(root, &name, bytes).map(|text| (name, text))
        })
        .collect()
}

#[cfg(test)]
mod tests;
