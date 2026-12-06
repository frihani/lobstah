//! Full-text search rules (SPEC section 72): which rows exist, how a query is rewritten, how hits rank and fold.
//! No IO. The engine and the disk live in other crates.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

/// Marker byte before a matched term (72.6, snippet rule 1).
pub const OPEN: char = '\u{1}';
/// Marker byte after a matched term.
pub const CLOSE: char = '\u{2}';
/// Most bytes of a document the index reads (72.3 rule 7).
pub const DOC_MAX_BYTES: usize = 65536;
/// Words of context in a snippet.
pub const SNIPPET_TOKENS: u32 = 18;
/// The snippet separator.
pub const SNIPPET_GAP: &str = " ... ";
/// Default hit limit of `search.query`.
pub const QUERY_LIMIT: usize = 20;
/// Default hit limit of `search.tasks`.
pub const TASKS_LIMIT: usize = 50;

/// The kind of an index row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Prompt,
    Reply,
    Doc,
}

impl Kind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Reply => "reply",
            Self::Doc => "doc",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        [Self::Prompt, Self::Reply, Self::Doc].into_iter().find(|k| k.as_str() == text)
    }

    /// The row weight (72.3).
    #[must_use]
    pub fn weight(self) -> f64 {
        match self {
            Self::Prompt => 1.0,
            Self::Reply => 0.5,
            Self::Doc => 0.8,
        }
    }
}

/// One row as stored. `stamp` is RFC 3339 UTC, or empty.
#[derive(Clone, PartialEq)]
pub struct IndexRow {
    pub kind: Kind,
    pub lineage: String,
    pub title: String,
    pub body: String,
    pub path: String,
    pub stamp: String,
}

/// Shows sizes only, so a failed assertion never prints indexed text.
impl core::fmt::Debug for IndexRow {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("IndexRow")
            .field("kind", &self.kind)
            .field("body_bytes", &self.body.len())
            .finish_non_exhaustive()
    }
}

/// Removes both marker bytes (72.3 rule 10).
#[must_use]
pub fn strip_markers(text: &str) -> String {
    text.chars().filter(|c| *c != OPEN && *c != CLOSE).collect()
}

fn row(kind: Kind, lineage: &str, title: &str, body: &str, path: &str, stamp: &str) -> Option<IndexRow> {
    let (title, body) = (strip_markers(title), strip_markers(body));
    // Rule 3 and 8: a blank part is no row. Rule 9: no row with both empty.
    if body.trim().is_empty() || (title.is_empty() && body.is_empty()) {
        return None;
    }
    Some(IndexRow { kind, lineage: lineage.to_owned(), title, body, path: path.to_owned(), stamp: stamp.to_owned() })
}

/// The rows of one finished turn (72.3 rules 1, 3, 10). The caller skips `IN_PROGRESS` turns (rule 2).
/// The stamp is the end time, else the start time.
#[must_use]
pub fn turn_rows(task: &str, title: &str, prompt: &str, reply: &str, started: &str, ended: &str) -> Vec<IndexRow> {
    let stamp = if ended.is_empty() { started } else { ended };
    [(Kind::Prompt, prompt), (Kind::Reply, reply)]
        .iter()
        .filter_map(|(k, t)| row(*k, task, title, t, "", stamp))
        .collect()
}

/// The row of one document (72.3 rules 8, 10). `folder` is the cleaned folder path.
#[must_use]
pub fn doc_row(folder: &str, name: &str, path: &str, text: &str, modified_ns: i64) -> Option<IndexRow> {
    let stamp = rfc3339(modified_ns.div_euclid(1_000_000_000));
    row(Kind::Doc, folder, name, text, path, &stamp)
}

/// True for a folder name the index reads: not empty and not starting with a dot (72.3 rule 6).
#[must_use]
pub fn is_doc_folder(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.')
}

/// True for a file name that matches `*.md` (72.3 rule 5).
#[must_use]
pub fn is_doc_file(name: &str) -> bool {
    name.ends_with(".md")
}

/// A lexical clean: no empty part, no `.` part, no trailing slash. A `..` part is kept.
#[must_use]
pub fn clean_path(path: &str) -> String {
    let lead = if path.starts_with('/') { "/" } else { "" };
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    let mut out = String::from(lead); // no-mut: built piece by piece
    out.push_str(&parts.join("/"));
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Wraps each bare term with a non-word character in double quotes (72.6 rules 2 to 4).
/// A trailing `*` stays outside. Quoted text, spaces, parentheses, commas and plain words pass through.
#[must_use]
pub fn rewrite_query(query: &str) -> String {
    let delimiter = |c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | '"');
    let mut out = String::new(); // no-mut: built piece by piece
    let mut rest = query;
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            // A quoted phrase passes through. An unmatched quote passes to the end, and the engine rejects it.
            let end = rest[1..].find('"').map_or(rest.len(), |i| i + 2);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
        } else if delimiter(c) {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        } else {
            let end = rest.find(delimiter).unwrap_or(rest.len());
            let term = &rest[..end];
            let (base, star) = term.strip_suffix('*').map_or((term, ""), |b| (b, "*"));
            if base.is_empty() || base.chars().all(is_word) {
                out.push_str(term);
            } else {
                out.push('"');
                out.push_str(base);
                out.push('"');
                out.push_str(star);
            }
            rest = &rest[end..];
        }
    }
    out
}

/// The invalid-request text for a query the engine rejects (72.6 rule 5). `detail` has no engine prefix.
#[must_use]
pub fn invalid_message(query: &str, detail: &str) -> String {
    let quoted: String = query
        .chars()
        .flat_map(|c| match c {
            '"' => alloc::vec!['\\', '"'],
            '\\' => alloc::vec!['\\', '\\'],
            '\n' => alloc::vec!['\\', 'n'],
            '\t' => alloc::vec!['\\', 't'],
            c => alloc::vec![c],
        })
        .collect();
    alloc::format!("\"{quoted}\" is not a valid search: {detail} (AND, OR, NOT and \"quoted phrases\" are supported)")
}

/// Drops the `fts5: ` prefix the engine puts before its detail.
#[must_use]
pub fn engine_detail(message: &str) -> &str {
    message.strip_prefix("fts5: ").unwrap_or(message)
}

/// Rows to read from the engine before folding (72.6 ranking rule 3).
#[must_use]
pub fn scan_rows(limit: usize) -> usize {
    limit.saturating_mul(25).max(200)
}

/// A limit of zero or less means the default (72.6 ranking rule 6).
#[must_use]
pub fn effective_limit(limit: Option<i64>, default: usize) -> usize {
    limit.and_then(|l| usize::try_from(l).ok()).filter(|l| *l > 0).unwrap_or(default)
}

/// The snippet text: the body match, else the title match, then folded onto one line (72.6 snippet rules 3 to 5).
/// Markers stay only when `highlight` is set.
#[must_use]
pub fn pick_snippet(body: &str, title: &str, highlight: bool) -> String {
    let chosen = if !body.contains(OPEN) && title.contains(OPEN) { title } else { body };
    let text = if highlight { chosen.to_owned() } else { strip_markers(chosen) };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One engine row: the raw bm25 value and the snippet already picked.
#[derive(Clone, Debug, PartialEq)]
pub struct RawHit {
    pub kind: Kind,
    pub lineage: String,
    pub title: String,
    pub path: String,
    pub stamp: String,
    pub raw: f64,
    pub snippet: String,
}

/// A ranked hit. `score` is larger for a better match.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub kind: Kind,
    pub lineage: String,
    pub title: String,
    pub path: String,
    pub stamp: String,
    pub snippet: String,
    pub score: f64,
}

/// Sorts best first. The sort is stable, so equal scores keep their order.
fn sort_best<T>(list: &mut [T], score: impl Fn(&T) -> f64) {
    list.sort_by(|a, b| score(b).total_cmp(&score(a)));
}

/// Flips the sign, applies the weight, keeps the best row per lineage, sorts and cuts (72.6 ranking rules 1 to 7).
/// A tie keeps the row seen first.
#[must_use]
pub fn rank(raw: Vec<RawHit>, limit: usize) -> Vec<Hit> {
    let mut folded: Vec<Hit> = Vec::new(); // no-mut: built row by row
    for r in raw {
        let score = -r.raw * r.kind.weight();
        let hit = Hit {
            kind: r.kind,
            lineage: r.lineage,
            title: r.title,
            path: r.path,
            stamp: r.stamp,
            snippet: r.snippet,
            score,
        };
        match folded.iter_mut().find(|h| h.lineage == hit.lineage) {
            Some(old) if hit.score > old.score => *old = hit,
            Some(_) => {}
            None => folded.push(hit),
        }
    }
    sort_best(&mut folded, |h| h.score);
    folded.truncate(limit);
    folded
}

/// A task as `search.tasks` maps it: the id and the planned folder path, if any.
#[derive(Clone, Copy, Debug)]
pub struct TaskKey<'a> {
    pub id: &'a str,
    pub folder: Option<&'a str>,
}

/// A hit mapped to its task.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskHit {
    pub task_id: String,
    pub kind: Kind,
    pub snippet: String,
    pub stamp: String,
    pub score: f64,
}

/// Maps hits to tasks by id or cleaned folder path, drops the rest, keeps the best per task (72.7).
/// A tie keeps the first seen.
#[must_use]
pub fn map_tasks(hits: &[Hit], tasks: &[TaskKey<'_>], limit: usize) -> Vec<TaskHit> {
    let mut out: Vec<TaskHit> = Vec::new(); // no-mut: built hit by hit
    for h in hits {
        let owner = tasks.iter().find(|t| t.id == h.lineage || t.folder.is_some_and(|f| clean_path(f) == h.lineage));
        let Some(owner) = owner else { continue };
        let mapped = TaskHit {
            task_id: owner.id.to_owned(),
            kind: h.kind,
            snippet: h.snippet.clone(),
            stamp: h.stamp.clone(),
            score: h.score,
        };
        match out.iter_mut().find(|m| m.task_id == mapped.task_id) {
            Some(old) if mapped.score > old.score => *old = mapped,
            Some(_) => {}
            None => out.push(mapped),
        }
    }
    sort_best(&mut out, |h| h.score);
    out.truncate(limit);
    out
}

/// Seconds since the epoch of `YYYY-MM-DDTHH:MM:SS`. Fraction and zone are ignored.
#[must_use]
pub fn epoch_secs(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (y, shifted) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * shifted + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + num(11, 13)? * 3600 + num(14, 16)? * 60 + num(17, 19)?)
}

/// `YYYY-MM-DDTHH:MM:SSZ` of seconds since the epoch.
#[must_use]
pub fn rfc3339(secs: i64) -> String {
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    alloc::format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

#[cfg(test)]
mod tests;
