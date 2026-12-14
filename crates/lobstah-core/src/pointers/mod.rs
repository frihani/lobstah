//! Pointers to earlier work (PARITY_SPEC A1, rules 9 to 23): the pure half of the Go `internal/app/pointers.go`.
//!
//! The caller owns the clock, the index and the config gate. Nothing here does IO.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::search::Kind;

#[cfg(test)]
mod tests;

/// Time budget of the whole resolver, in milliseconds. The caller enforces it.
pub const BUDGET_MS: u64 = 250;
/// Most lines in the block.
pub const MAX_POINTERS: usize = 3;
/// Fewest terms worth a search (rule 13).
pub const MIN_TERMS: usize = 2;
/// Most terms read from a prompt.
pub const MAX_TERMS: usize = 8;
/// Share of the index a term may match, as a divisor: one tenth.
pub const TERM_FRACTION_DIVISOR: u64 = 10;
/// Most terms in the AND query.
pub const AND_TERMS: usize = 3;
/// Fewest terms that may reach the AND query (rule 16).
pub const MIN_AND_TERMS: usize = 2;
/// Rows to ask the index for: `MAX_POINTERS` plus two spare.
pub const SEARCH_LIMIT: usize = MAX_POINTERS + 2;

/// The first lines of the block, up to and including the blank line.
const HEADER: &str = "## Earlier work that matches this\n\
Task folders whose text matches what you were just asked. Nobody has read\n\
them yet, and they may be irrelevant. Open one only if it looks useful.\n\n";

/// Words too common to discriminate (rule 12).
const STOPWORDS: [&str; 49] = [
    "the", "and", "for", "with", "that", "this", "from", "have", "has", "was", "are", "you", "our", "can", "not",
    "but", "all", "any", "get", "let", "lets", "please", "need", "want", "would", "should", "could", "what", "when",
    "where", "which", "into", "over", "then", "than", "now", "out", "use", "run", "add", "make", "also", "just",
    "like", "about", "continue", "task", "lobstah", "claude",
];

/// One search hit, as far as the block needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate<'a> {
    pub kind: Kind,
    pub title: &'a str,
    pub path: &'a str,
}

fn is_word_char(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric() || c == '-' || c == '_'
}

/// The words of a prompt worth searching for (rules 9 to 12). At most [`MAX_TERMS`], in prompt order.
#[must_use]
pub fn terms(prompt: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new(); // no-mut: filled word by word
    for field in prompt.split(|c: char| !is_word_char(c)).filter(|f| !f.is_empty()) {
        if out.len() == MAX_TERMS {
            break;
        }
        let word = field.trim_matches(['-', '_']).to_lowercase();
        // Byte length, as Go `len(word)`.
        if word.len() < 4 || STOPWORDS.contains(&word.as_str()) || out.contains(&word) {
            continue;
        }
        if word.chars().any(char::is_alphabetic) {
            out.push(word);
        }
    }
    out
}

/// True when a term list is long enough to search (rules 13 and 16).
#[must_use]
pub fn enough(terms: &[String]) -> bool {
    terms.len() >= MIN_TERMS
}

/// [`terms`], or `None` when fewer than [`MIN_TERMS`] remain (rule 13).
#[must_use]
pub fn usable_terms(prompt: &str) -> Option<Vec<String>> {
    Some(terms(prompt)).filter(|t| enough(t))
}

/// The most rows a term may match: `max(1, floor(index_size / 10))`.
/// Go computes `int(float64(size) * 0.10)`. The double 0.1 is above one tenth, so the product never rounds below
/// an integer, and the floor equals integer division by 10.
#[must_use]
pub const fn ceiling(index_size: u64) -> u64 {
    let c = index_size / TERM_FRACTION_DIVISOR;
    if c < 1 { 1 } else { c }
}

/// Keeps the terms that discriminate, rarest first, at most [`AND_TERMS`] (rules 15 and 16).
/// `counted` holds `(term, document frequency)`. The caller leaves out a term whose lookup failed.
/// Returns `None` when the index is empty or fewer than [`MIN_AND_TERMS`] remain.
#[must_use]
pub fn distinctive(counted: &[(String, u64)], index_size: u64) -> Option<Vec<String>> {
    if index_size == 0 {
        return None;
    }
    let top = ceiling(index_size);
    let mut kept: Vec<&(String, u64)> = counted.iter().filter(|(_, n)| *n != 0 && *n <= top).collect(); // no-mut: sorted below
    kept.sort_by_key(|(_, n)| *n);
    let out: Vec<String> = kept.into_iter().take(AND_TERMS).map(|(t, _)| t.clone()).collect();
    (out.len() >= MIN_AND_TERMS).then_some(out)
}

/// The FTS5 query: each term a quoted phrase, joined with ` AND ` (rule 17).
/// A term holds only letters, digits, `-` and `_`, so no double quote can reach the phrase. Go does not escape either.
#[must_use]
pub fn query(terms: &[String]) -> String {
    let quoted: Vec<String> = terms.iter().map(|t| format!("\"{t}\"")).collect();
    quoted.join(" AND ")
}

/// The context block (rules 19 to 23), or `None` when no hit qualifies.
/// A hit counts when its kind is `doc`, its path is not empty, and its path does not start with `task_path`
/// (the check is off when `task_path` is empty). No trailing newline.
#[must_use]
pub fn block(hits: &[Candidate<'_>], task_path: &str) -> Option<String> {
    let lines: Vec<String> = hits
        .iter()
        .filter(|h| h.kind == Kind::Doc && !h.path.is_empty())
        .filter(|h| task_path.is_empty() || !h.path.starts_with(task_path))
        .take(MAX_POINTERS)
        .map(|h| format!("- {}\n  {}", h.title, h.path))
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(format!("{HEADER}{}", lines.join("\n")))
}
