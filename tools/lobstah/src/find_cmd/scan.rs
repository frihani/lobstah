//! The fallback scan of the task folders, used when the search index cannot answer (PARITY C6.4).
//!
//! It reads only regular files inside the task directory, never follows a link, and never prints a control character.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use crate::picker::markdown::strip_controls;
use rustix::fs::{CWD, Mode, OFlags, openat};

/// A file larger than this is skipped.
const MAX_FILE_BYTES: u64 = 1 << 20;
/// A printed line is cut to this many characters.
const MAX_LINE_CHARS: usize = 200;

/// One folder that matched: its name, its best line (may be empty) and its hit count.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Found {
    pub folder: String,
    pub line: String,
    pub hits: usize,
}

fn count(lower: &str, terms: &[String]) -> usize {
    terms.iter().filter(|t| lower.contains(t.as_str())).count()
}

/// The text of a regular file of at most 1 MiB. A link, a folder, a big file or a read error gives `None`.
fn read_regular(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(openat(CWD, path, flags, Mode::empty()).ok()?);
    let open = file.metadata().ok()?;
    if !open.file_type().is_file() || open.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::new(); // no-mut: read_to_end fills it
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (u64::try_from(bytes.len()).ok()? <= MAX_FILE_BYTES).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// A line made safe to print: no control or escape characters, blanks collapsed, at most 200 characters.
fn tidy(line: &str) -> String {
    let flat = strip_controls(line).split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(MAX_LINE_CHARS) {
        Some((end, _)) => format!("{} ...", flat.get(..end).unwrap_or("")),
        None => flat,
    }
}

/// The best line of a text and its hit count. The first line with the most terms wins.
fn best_line(text: &str, terms: &[String]) -> (String, usize) {
    text.lines().fold((String::new(), 0), |best, line| {
        let hits = count(&line.to_lowercase(), terms);
        if hits > best.1 { (tidy(line), hits) } else { best }
    })
}

fn markdown_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    // no-mut: sorted in place below
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".md"))
        .collect(); // no-mut: sorted below
    names.sort();
    names
}

fn score(root: &Path, folder: &str, terms: &[String]) -> Found {
    let start = Found { folder: folder.to_owned(), line: String::new(), hits: count(&folder.to_lowercase(), terms) };
    let dir = root.join(folder);
    markdown_names(&dir).iter().filter_map(|n| read_regular(&dir.join(n))).fold(start, |best, text| {
        let (line, hits) = best_line(&text, terms);
        if hits > best.hits { Found { line, hits, ..best } } else { best }
    })
}

/// Scans the top-level folders of `root`, skipping hidden ones and links. Best first, at most `limit`.
///
/// # Errors
///
/// Fails when `root` cannot be listed.
pub(super) fn scan(root: &Path, terms: &[String], limit: usize) -> io::Result<Vec<Found>> {
    // no-mut: sorted in place below
    let mut names: Vec<String> = fs::read_dir(root)?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect(); // no-mut: sorted below
    names.sort();
    let mut found: Vec<Found> = names.iter().map(|n| score(root, n, terms)).filter(|f| f.hits > 0).collect(); // no-mut: sorted below
    found.sort_by_key(|f| std::cmp::Reverse(f.hits));
    found.truncate(limit);
    Ok(found)
}

#[cfg(test)]
mod tests;
