//! The pure rules of the `links` phase: `[[target]]` references, code stripping, target names and the graph counts.

use std::collections::{BTreeMap, BTreeSet};

/// The longest run after the first character of a target: `{0,120}` in the original pattern.
const TARGET_TAIL_MAX: usize = 120;
/// How many dangling targets the report lists.
pub(super) const TOP_DANGLING: usize = 10;

/// Blanks code spans and fenced blocks with spaces, byte for byte, so offsets stay put.
/// A fence is three backticks to the next three. An inline span is a backtick, no backtick or newline, a backtick.
pub(super) fn strip_code(text: &str) -> String {
    let bytes = text.as_bytes();
    let blank = |from: usize, to: usize| std::iter::repeat_n(b' ', to - from);
    let mut out = Vec::with_capacity(bytes.len()); // no-mut: filled span by span
    let mut i = 0; // no-mut: walks the text
    while i < bytes.len() {
        let end = span_end(text, i);
        if let Some(end) = end {
            out.extend(blank(i, end));
            i = end;
        } else {
            out.extend(bytes.get(i).copied());
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The end of a code span that starts at byte `i`, if one starts there.
fn span_end(text: &str, i: usize) -> Option<usize> {
    let rest = text.get(i..)?;
    if let Some(body) = rest.strip_prefix("```")
        && let Some(close) = body.find("```")
    {
        return Some(i + 3 + close + 3);
    }
    let body = rest.strip_prefix('`')?;
    let stop = body.find(['`', '\n'])?;
    (body.as_bytes().get(stop) == Some(&b'`')).then_some(i + 1 + stop + 1)
}

fn is_head(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_tail(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'.' | b'-' | b'/')
}

/// The raw target of a `[[...]]` that starts at byte `i`, and the byte after its end.
fn wikilink_at(bytes: &[u8], i: usize) -> Option<(&str, usize)> {
    if bytes.get(i..i + 2)? != b"[[" || !is_head(*bytes.get(i + 2)?) {
        return None;
    }
    let run = bytes.get(i + 3..)?.iter().take_while(|b| is_tail(**b)).count();
    let end = i + 3 + run;
    if run > TARGET_TAIL_MAX || bytes.get(end..end + 2)? != b"]]" {
        return None;
    }
    Some((std::str::from_utf8(bytes.get(i + 2..end)?).ok()?, end + 2))
}

/// Every `[[target]]` in `text`, raw, in order. Matches do not overlap.
pub(super) fn wikilinks(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut found = Vec::new(); // no-mut: filled by the scan
    let mut i = 0; // no-mut: walks the text
    while i < bytes.len() {
        match wikilink_at(bytes, i) {
            Some((target, next)) => {
                found.push(target);
                i = next;
            }
            None => i += 1,
        }
    }
    found
}

/// Lower case, trimmed, runs of white space folded to one hyphen.
pub(super) fn normalise(text: &str) -> String {
    text.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join("-")
}

fn two_digits(b: &[u8], at: usize) -> bool {
    b.get(at..at + 2).is_some_and(|d| d.iter().all(u8::is_ascii_digit))
}

/// A folder name without its `[done_|living_]MM-DD_HH_` prefix. The name itself when it has none.
pub(super) fn topic_of(name: &str) -> &str {
    let body = name.strip_prefix("done_").or_else(|| name.strip_prefix("living_")).unwrap_or(name);
    for text in [body, name] {
        let b = text.as_bytes();
        if two_digits(b, 0)
            && b.get(2) == Some(&b'-')
            && two_digits(b, 3)
            && b.get(5) == Some(&b'_')
            && two_digits(b, 6)
            && b.get(8) == Some(&b'_')
        {
            return text.get(9..).unwrap_or(name);
        }
    }
    name
}

/// What a reference can resolve to: each folder by its full name and by its topic.
/// A full name always sets its key. A topic never replaces a key that is already set.
/// `folders` are `(name, path)` pairs in name order.
pub(super) fn targets(folders: &[(String, String)]) -> BTreeMap<String, String> {
    // no-mut: the fold fills the map
    folders.iter().fold(BTreeMap::new(), |mut map, (name, path)| {
        map.insert(normalise(name), path.clone());
        let topic = topic_of(name);
        let key = normalise(topic);
        if topic != name && !key.is_empty() {
            map.entry(key).or_insert_with(|| path.clone());
        }
        map
    })
}

/// The counts the phase reports.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Graph {
    pub links: usize,
    pub targets: usize,
    pub dangling: usize,
    /// `(target, files that wrote it, the first such file by path)`, most written first.
    pub top: Vec<(String, usize, String)>,
}

/// The `(file, target)` pairs one document writes.
pub(super) fn doc_pairs(path: &str, text: &str) -> Vec<(String, String)> {
    let stripped = strip_code(text);
    wikilinks(&stripped).into_iter().map(normalise).filter(|t| !t.is_empty()).map(|t| (path.to_owned(), t)).collect()
}

/// Builds the graph from `(path, text)` documents. One link is one `(file, target)` pair.
#[cfg(test)]
pub(super) fn graph(docs: &[(String, String)], known: &BTreeMap<String, String>) -> Graph {
    let pairs = docs.iter().flat_map(|(path, text)| doc_pairs(path, text)).collect();
    graph_of(&pairs, known)
}

/// Builds the graph from the link table alone.
pub(super) fn graph_of(pairs: &BTreeSet<(String, String)>, known: &BTreeMap<String, String>) -> Graph {
    let dangling: Vec<&(String, String)> = pairs.iter().filter(|(_, t)| !known.contains_key(t)).collect();
    // no-mut: the fold counts files per target and keeps the smallest path
    let by_target = dangling.iter().fold(BTreeMap::<&str, (usize, &str)>::new(), |mut map, (path, target)| {
        let entry = map.entry(target.as_str()).or_insert((0, path.as_str()));
        entry.0 += 1;
        entry.1 = entry.1.min(path.as_str());
        map
    });
    let mut top: Vec<(String, usize, String)> = // no-mut: sorted and cut below
        by_target.into_iter().map(|(t, (n, p))| (t.to_owned(), n, p.to_owned())).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))); // no-mut: sort in place
    top.truncate(TOP_DANGLING); // no-mut: cut in place
    Graph { links: pairs.len(), targets: known.len(), dangling: dangling.len(), top }
}
