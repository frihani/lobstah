//! The `folders` phase: task folders whose own documents say the work went quiet. Read-only.
//!
//! It reads the tasks root on disk, so it also sees folders from before Lobstah kept task rows.
//! It renames nothing, adds no prefix and edits no `Status:` line.

use std::error::Error;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::Path;
use std::time::UNIX_EPOCH;

use super::age::{human_age, plural};
use super::folder_scan::{is_open, scan_head, skip_folder};
use super::report::Finding;
use super::stale::Outcome;

type Failure = Box<dyn Error>;

/// The most bytes read from the head of one document.
const HEAD_BYTES: u64 = 64 * 1024;

fn epoch_of(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// The first lines of a regular file. Anything else, or an unreadable file, gives no lines.
fn head_lines(path: &Path) -> Vec<String> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return Vec::new();
    }
    let Ok(file) = File::open(path) else { return Vec::new() };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Vec::new();
    }
    let mut bytes = Vec::new(); // no-mut: read_to_end needs &mut
    if file.take(HEAD_BYTES).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    String::from_utf8_lossy(&bytes).split('\n').map(|l| l.trim_end_matches('\r').to_owned()).collect()
}

/// The status word and the update time of a folder: from the first document that holds a status.
/// With no date in the text, the newest `*.md` modified time stands in. `None` when no document has a status.
fn folder_status(dir: &Path, offset: i64) -> Option<(String, i64)> {
    // no-mut: sorted below
    let mut docs: Vec<String> = fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".md"))
        .collect();
    docs.sort(); // no-mut: sort in place
    let newest = docs.iter().filter_map(|n| fs::metadata(dir.join(n)).ok()).map(|m| epoch_of(&m)).max()?;
    let (status, updated) = docs
        .iter()
        .map(|n| scan_head(&head_lines(&dir.join(n)), offset))
        .find(|h| !h.status.is_empty())
        .map(|h| (h.status, h.updated))?;
    Some((status, updated.unwrap_or(newest)))
}

/// Reports open folders under `root` idle for `threshold` seconds or more. `offset` is the local zone offset.
///
/// # Errors
///
/// Fails when the root exists but cannot be listed.
pub(super) fn folders(root: Option<&Path>, now: i64, threshold: i64, offset: i64) -> Result<Outcome, Failure> {
    let Some(root) = root.filter(|r| !r.as_os_str().is_empty()) else {
        return Ok(Outcome::skipped("no task directory configured"));
    };
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(Outcome::skipped("the task directory does not exist yet"));
        }
        Err(e) => return Err(e.into()),
    };
    let cutoff = now - threshold;
    let seen: Vec<(String, String, i64)> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| !skip_folder(name))
        .filter_map(|name| folder_status(&root.join(&name), offset).map(|(status, at)| (name, status, at)))
        .collect();
    let scanned = seen.len();
    // no-mut: sorted below
    let mut found: Vec<Finding> = seen
        .into_iter()
        .filter(|(_, status, at)| is_open(status) && *at <= cutoff)
        .map(|(name, status, at)| Finding {
            detail: format!("{status}, last updated {}", human_age(now - at)),
            path: root.join(&name).to_string_lossy().into_owned(),
            title: name,
            ..Finding::default()
        })
        .collect();
    found.sort_by(|a, b| a.title.cmp(&b.title)); // no-mut: sort in place
    let age = human_age(threshold);
    let n = found.len();
    let summary = if found.is_empty() {
        format!("no open folder of {scanned} has been idle longer than {age}")
    } else {
        format!("{n} of {scanned} open {} idle longer than {age}", plural(n, "folder", "folders"))
    };
    Ok(Outcome { summary, findings: found, skipped: false })
}
