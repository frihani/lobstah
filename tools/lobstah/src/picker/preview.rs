//! The preview pane (SPEC B7). Pure: `frame` draws one string, `step` applies one key. The terminal loop is in
//! `run`. Counts are runes. Scroll keys: PageUp, PageDown, Up, Down, Home, End; `/` and `?` search, `n` and `N`
//! jump; Esc, Ctrl-C or Space go back to the list; Enter resumes the task.

use super::keys::Key;
use super::markdown::{History, Kind, Line, history_lines, pane_lines};
use super::text::{styled, truncate};

const DIM: &str = "\x1b[38;5;246m";
const BOLD: &str = "\x1b[1m\x1b[38;5;231m";
const CODE: &str = "\x1b[38;5;153m";
const BAND: &str = "\x1b[48;5;237m\x1b[38;5;231m";
const HIT: &str = "\x1b[7m";

/// What the pane shows: a history, or one message (an RPC error, or no history).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    History(History),
    Message(String),
}

/// What the caller does after a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Stay,
    Back,
    Resume,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    title: String,
    id: String,
    source: Source,
    /// The first shown row. `usize::MAX` means the bottom, and is clamped on use.
    top: usize,
    /// The search prompt text while the prompt is open.
    input: Option<String>,
    query: String,
    forward: bool,
    status: String,
}

impl Preview {
    #[must_use]
    pub fn new(title: &str, id: &str, source: Source) -> Self {
        Self {
            title: super::markdown::strip_controls(title),
            id: super::markdown::strip_controls(id),
            source,
            top: usize::MAX,
            input: None,
            query: String::new(),
            forward: true,
            status: String::new(),
        }
    }
}

/// The wrapped rows for width `w`.
fn lines(p: &Preview, w: usize) -> Vec<Line> {
    let plain = |text: &str, kind| Line { text: text.to_owned(), kind };
    match &p.source {
        Source::Message(m) => vec![plain(m, Kind::Plain)],
        Source::History(h) if h.turns.is_empty() && h.pane.trim().is_empty() => {
            vec![plain("No history for this task yet.", Kind::Dim)]
        }
        Source::History(h) => {
            // no-mut: the pane rows are appended
            let mut out = history_lines(h, w);
            if !h.pane.trim().is_empty() {
                let rule = plain(&"─".repeat(w), Kind::Dim);
                if !out.is_empty() {
                    out.push(plain("", Kind::Plain));
                    out.extend([rule.clone(), plain("live pane", Kind::Dim), rule]);
                }
                out.extend(pane_lines(&h.pane, w));
            }
            out
        }
    }
}

fn page_of(size: (u16, u16)) -> usize {
    usize::from(size.1).saturating_sub(6).max(3)
}

fn max_top(len: usize, page: usize) -> usize {
    len.saturating_sub(page)
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// The start of each non-overlapping match, in runes. A query with no capital letter ignores case.
#[must_use]
pub fn match_starts(line: &str, q: &str) -> Vec<usize> {
    let fold = q.chars().all(|c| lower(c) == c);
    let norm = |s: &str| s.chars().map(|c| if fold { lower(c) } else { c }).collect::<Vec<_>>();
    let (hay, needle) = (norm(line), norm(q));
    // no-mut: the scan advances
    let mut at = 0usize;
    // no-mut: hits collect
    let mut out = Vec::new();
    while !needle.is_empty() && at + needle.len() <= hay.len() {
        if hay.get(at..at + needle.len()) == Some(needle.as_slice()) {
            out.push(at);
            at += needle.len();
        } else {
            at += 1;
        }
    }
    out
}

fn find_lines(rows: &[Line], q: &str) -> Vec<usize> {
    rows.iter().enumerate().filter(|(_, l)| !match_starts(&l.text, q).is_empty()).map(|(i, _)| i).collect()
}

/// Moves to the next hit in direction `forward`, wrapping. Sets the status.
fn jump(p: Preview, rows: &[Line], page: usize, forward: bool) -> Preview {
    let cap = max_top(rows.len(), page);
    let top = p.top.min(cap);
    let hits = find_lines(rows, &p.query);
    let (found, wrapped) = if forward {
        hits.iter().find(|&&h| h > top).map_or((hits.first(), true), |h| (Some(h), false))
    } else {
        hits.iter().rev().find(|&&h| h < top).map_or((hits.last(), true), |h| (Some(h), false))
    };
    match found {
        None => Preview { status: format!("not found: {}", p.query), top, ..p },
        Some(&line) => {
            let n = hits.iter().position(|&h| h == line).map_or(0, |i| i + 1);
            let note = if wrapped { " (wrapped)" } else { "" };
            let status = format!("{:?} {n}/{}{note}", p.query, hits.len());
            Preview { top: line.min(cap), status, ..p }
        }
    }
}

fn prompt_key(p: Preview, input: String, key: &Key, rows: &[Line], page: usize) -> (Preview, Flow) {
    let with = |p: Preview, input: Option<String>| Preview { input, ..p };
    match key {
        Key::Esc | Key::CtrlC => (with(p, None), Flow::Stay),
        Key::CtrlU => (with(p, Some(String::new())), Flow::Stay),
        Key::Backspace if input.is_empty() => (with(p, None), Flow::Stay),
        Key::Backspace => (with(p, Some(input.chars().take(input.chars().count() - 1).collect())), Flow::Stay),
        Key::Enter if input.is_empty() => (with(p, None), Flow::Stay),
        Key::Enter => {
            let forward = p.forward;
            let p = Preview { query: input, input: None, ..p };
            (jump(p, rows, page, forward), Flow::Stay)
        }
        Key::Text(t) => {
            (with(p, Some(format!("{input}{}", t.chars().filter(|c| !c.is_control()).collect::<String>()))), Flow::Stay)
        }
        _ => (with(p, Some(input)), Flow::Stay),
    }
}

fn text_key(p: Preview, t: &str, rows: &[Line], page: usize) -> (Preview, Flow) {
    // no-mut: the iterator advances
    let mut chars = t.chars();
    let rest = chars.as_str().get(1..).unwrap_or_default().to_owned();
    match chars.next() {
        Some(' ') => (p, Flow::Back),
        Some(c @ ('/' | '?')) => (Preview { input: Some(rest), forward: c == '/', ..p }, Flow::Stay),
        Some(c @ ('n' | 'N')) if !p.query.is_empty() => {
            let forward = p.forward == (c == 'n');
            (jump(p, rows, page, forward), Flow::Stay)
        }
        _ => (p, Flow::Stay),
    }
}

/// One key applied to the pane at `size`.
#[must_use]
pub fn step(p: Preview, key: &Key, size: (u16, u16)) -> (Preview, Flow) {
    let page = page_of(size);
    let rows = lines(&p, usize::from(size.0).max(4));
    if let Some(input) = p.input.clone() {
        return prompt_key(p, input, key, &rows, page);
    }
    let cap = max_top(rows.len(), page);
    let top = p.top.min(cap);
    let moved = |p: Preview, top: usize| (Preview { top: top.min(cap), status: String::new(), ..p }, Flow::Stay);
    match key {
        Key::Enter => (p, Flow::Resume),
        Key::Esc | Key::CtrlC => (p, Flow::Back),
        Key::PageUp => moved(p, top.saturating_sub(page - 1)),
        Key::PageDown => moved(p, top + page - 1),
        Key::Up => moved(p, top.saturating_sub(1)),
        Key::Down => moved(p, top + 1),
        Key::Home => moved(p, 0),
        Key::End => moved(p, cap),
        Key::Text(t) => text_key(p, t, &rows, page),
        _ => (p, Flow::Stay),
    }
}

fn header(title: &str, id: &str, w: usize, color: bool) -> String {
    let width = w.saturating_sub(1);
    let avail = width.saturating_sub(id.chars().count() + 4);
    if avail < 4 {
        return format!("  {}", styled(&truncate(title, width.saturating_sub(2)), &[BOLD], color));
    }
    let shown = truncate(title, avail);
    let pad = width.saturating_sub(2 + shown.chars().count() + id.chars().count());
    format!("  {}{}{}", styled(&shown, &[BOLD], color), " ".repeat(pad), styled(id, &[DIM], color))
}

fn row_text(line: &Line, q: &str, w: usize, color: bool) -> String {
    let text = truncate_hard(&line.text, w);
    let code = match line.kind {
        Kind::Plain => "",
        Kind::Dim => DIM,
        Kind::Prompt => BAND,
        Kind::Heading => BOLD,
        Kind::Code => CODE,
    };
    let base = |s: &str, hit: bool| match (code, hit) {
        (_, true) => styled(s, &[code, HIT], true),
        ("", false) => s.to_owned(),
        (c, false) => styled(s, &[c], color),
    };
    let chars: Vec<char> = text.chars().collect();
    let len = q.chars().count();
    // no-mut: the cut point advances
    let mut at = 0usize;
    // no-mut: the row grows
    let mut out = String::new();
    for s in match_starts(&text, q).into_iter().filter(|_| len > 0) {
        out.push_str(&base(&chars.get(at..s).unwrap_or_default().iter().collect::<String>(), false));
        out.push_str(&base(&chars.get(s..s + len).unwrap_or_default().iter().collect::<String>(), true));
        at = s + len;
    }
    out.push_str(&base(&chars.get(at..).unwrap_or_default().iter().collect::<String>(), false));
    out
}

fn truncate_hard(s: &str, w: usize) -> String {
    s.chars().take(w).collect()
}

fn hint(p: &Preview, shown: (usize, usize, usize), page: usize) -> String {
    if let Some(input) = &p.input {
        return format!("{}{input}", if p.forward { '/' } else { '?' });
    }
    let (top, end, len) = shown;
    let scroll = if len > page { format!("pgup/pgdn: scroll ({}-{end} of {len}) · ", top + 1) } else { String::new() };
    let status = if p.status.is_empty() { String::new() } else { format!("{} · ", p.status) };
    format!("{status}{scroll}enter: resume · esc: back · /: search")
}

/// One frame for `size`: absolute rows, no newline, no clear.
#[must_use]
pub fn frame(p: &Preview, size: (u16, u16), color: bool) -> String {
    let w = usize::from(size.0).max(4);
    let page = page_of(size);
    let rows = lines(p, w);
    let top = p.top.min(max_top(rows.len(), page));
    let end = (top + page).min(rows.len());
    let rule = styled(&"─".repeat(w), &[DIM], color);
    // no-mut: rows are appended in order
    let mut out: Vec<String> = vec![header(&p.title, &p.id, w, color), rule.clone(), String::new()];
    let q = if p.input.is_some() { "" } else { p.query.as_str() };
    out.extend((0..page).map(|i| rows.get(top + i).map_or_else(String::new, |l| row_text(l, q, w, color))));
    out.extend([String::new(), rule]);
    let hint = styled(&truncate(&hint(p, (top, end, rows.len()), page), w), &[DIM], color);
    out.push(hint);
    let body = out.iter().enumerate().map(|(i, r)| format!("\x1b[{};1H{r}\x1b[K", i + 1)).collect::<Vec<_>>().concat();
    format!("\x1b[?2026h\x1b[?7l{body}\x1b[J\x1b[?7h\x1b[?2026l")
}

#[cfg(test)]
mod tests;
