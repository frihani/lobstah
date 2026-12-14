//! History data and the plain lines of the preview pane (SPEC B7). Pure. Every text is stripped of control
//! characters and escape sequences first, so stored text can never move the cursor or inject input.

use std::iter::Peekable;
use std::str::Chars;

use serde_json::Value;

/// How a line is drawn. The text itself is plain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Dim,
    Prompt,
    Heading,
    Code,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub kind: Kind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub started_at: String,
    pub prompt: String,
    pub reply: String,
    pub failed: bool,
}

/// The `task.history` reply, with every text already stripped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    pub turns: Vec<Turn>,
    pub truncated: bool,
    pub pane: String,
}

fn skip_escape(it: &mut Peekable<Chars<'_>>) {
    match it.next() {
        Some('[') => {
            for c in it.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    break;
                }
            }
        }
        Some(']' | 'P' | '_' | '^' | 'X') => loop {
            match it.next() {
                None | Some('\x07') => break,
                Some('\x1b') => {
                    it.next();
                    break;
                }
                Some(_) => {}
            }
        },
        _ => {}
    }
}

/// Removes escape sequences and control characters. Newline and tab stay.
#[must_use]
pub fn strip_controls(s: &str) -> String {
    // no-mut: the output grows as the text is read
    let mut out = String::with_capacity(s.len());
    // no-mut: the reader advances
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => skip_escape(&mut it),
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn text_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).map(strip_controls).unwrap_or_default()
}

impl History {
    /// Reads a `task.history` reply. A missing field is empty.
    #[must_use]
    pub fn from_value(v: &Value) -> Self {
        let turns = v.get("turns").and_then(Value::as_array).map_or_else(Vec::new, |a| {
            a.iter()
                .map(|t| Turn {
                    started_at: text_of(t, "started_at"),
                    prompt: text_of(t, "prompt"),
                    reply: text_of(t, "reply"),
                    failed: t.get("failed").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect()
        });
        Self {
            turns,
            truncated: v.get("truncated").and_then(Value::as_bool).unwrap_or(false),
            pane: text_of(v, "pane"),
        }
    }
}

/// Cuts `text` into rows of at most `w` runes (at least 4). With `word` the cut falls on the last space.
#[must_use]
pub fn wrap(text: &str, w: usize, word: bool) -> Vec<String> {
    let w = w.max(4);
    let chars: Vec<char> = text.trim_end().replace('\t', "    ").chars().collect();
    // no-mut: rows collect
    let mut rows = Vec::new();
    // no-mut: the offset of the next row
    let mut start = 0usize;
    loop {
        let rest = chars.get(start..).unwrap_or_default();
        if rest.len() <= w {
            rows.push(rest.iter().collect());
            return rows;
        }
        let space = if word { (1..=w).rev().find(|&i| rest.get(i) == Some(&' ')) } else { None };
        let (take, skip) = space.map_or((w, w), |i| (i, i + 1));
        rows.push(rest.get(..take).unwrap_or_default().iter().collect());
        start += skip;
    }
}

fn dim(text: impl Into<String>) -> Line {
    Line { text: text.into(), kind: Kind::Dim }
}

fn blank() -> Line {
    Line { text: String::new(), kind: Kind::Plain }
}

/// A grey band: the first row starts with `❯ `, the others with two spaces, each padded to `w`.
fn prompt_lines(text: &str, w: usize) -> Vec<Line> {
    let rows = text.trim().split('\n').flat_map(|l| wrap(l, w.saturating_sub(2), true)).collect::<Vec<_>>();
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let text = format!("{}{r}", if i == 0 { "❯ " } else { "  " });
            Line { text: format!("{text:<w$}"), kind: Kind::Prompt }
        })
        .collect()
}

/// A light markdown treatment: fences dropped, code unwrapped by words, headings marked, text word wrapped.
fn reply_lines(text: &str, w: usize) -> Vec<Line> {
    let inner = w.saturating_sub(2);
    // no-mut: a fence toggles it
    let mut fenced = false;
    // no-mut: rows collect
    let mut rows: Vec<Line> = Vec::new();
    for raw in text.split('\n') {
        let line = raw.trim_end();
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
            rows.extend(wrap(line, inner, false).into_iter().map(|text| Line { text, kind: Kind::Code }));
        } else if let Some(head) = line.trim_start_matches('#').strip_prefix(' ').filter(|_| line.starts_with('#')) {
            rows.extend(wrap(head, inner, true).into_iter().map(|text| Line { text, kind: Kind::Heading }));
        } else {
            rows.extend(wrap(line, inner, true).into_iter().map(|text| Line { text, kind: Kind::Plain }));
        }
    }
    while rows.last().is_some_and(|l| l.text.is_empty()) {
        rows.pop();
    }
    // no-mut: set once the first row is seen
    let mut first = true;
    rows.into_iter()
        .map(|l| {
            let lead = if first && !l.text.is_empty() { "● " } else { "  " };
            first = first && l.text.is_empty();
            Line { text: format!("{lead}{}", l.text), kind: l.kind }
        })
        .collect()
}

/// The turns, oldest first, with the "older turns" note when the reply was cut.
#[must_use]
pub fn history_lines(h: &History, w: usize) -> Vec<Line> {
    // no-mut: rows collect
    let mut out = Vec::new();
    if h.truncated {
        out.extend([dim("(older turns not shown)"), blank()]);
    }
    for (i, t) in h.turns.iter().enumerate() {
        if i > 0 {
            out.push(blank());
        }
        if !t.started_at.is_empty() {
            out.extend([dim(format!("✻ {}", stamp(&t.started_at))), blank()]);
        }
        if !t.prompt.trim().is_empty() {
            out.extend(prompt_lines(&t.prompt, w));
            out.push(blank());
        }
        if !t.reply.trim().is_empty() {
            out.extend(reply_lines(&t.reply, w));
        } else if t.failed {
            out.push(dim("(no reply: the turn did not finish)"));
        }
    }
    out
}

/// The live pane text: hard wrapped, trailing blank rows dropped (one row stays).
#[must_use]
pub fn pane_lines(pane: &str, w: usize) -> Vec<Line> {
    // no-mut: trailing blank rows are popped
    let mut rows: Vec<String> = pane.split('\n').flat_map(|l| wrap(l, w, false)).collect();
    while rows.len() > 1 && rows.last().is_some_and(|l| l.trim().is_empty()) {
        rows.pop();
    }
    rows.into_iter().map(|text| Line { text, kind: Kind::Plain }).collect()
}

/// `2026-12-13T15:04:05Z` as `2026-12-13 15:04 UTC`. Anything else is shown as it is.
fn stamp(rfc: &str) -> String {
    match (rfc.get(..16), rfc.ends_with('Z')) {
        (Some(head), true) => format!("{} UTC", head.replace('T', " ")),
        (Some(head), false) => head.replace('T', " "),
        _ => rfc.to_owned(),
    }
}

#[cfg(test)]
mod tests;
