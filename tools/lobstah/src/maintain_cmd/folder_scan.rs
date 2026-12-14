//! The pure rules of the `folders` phase: skip names, the `Status:` and `Updated:` lines, and the date.

use crate::timefmt;

/// How many lines at the head of a document are read.
pub(super) const HEAD_LINES: usize = 20;

/// Folders the naming convention marks as not open work.
pub(super) fn skip_folder(name: &str) -> bool {
    name.starts_with("done_") || name.starts_with("living_") || name.starts_with('.') || name == "archive"
}

/// A status that means live work. Any word that is not `done`, `living` or `cut` counts as open.
pub(super) fn is_open(status: &str) -> bool {
    !matches!(status, "done" | "living" | "cut")
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r')
}

/// The text after `<name>`, an optional `**`, `:` and an optional `**`, for a line that starts at column zero.
/// The match is case-insensitive. `None` when the line is not that field or nothing follows the colon.
/// The asterisks float, so `Status:`, `**Status**:` and `**Status:**` all match.
fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let skip_stars = |s: &'a str| s.trim_start_matches('*');
    let skip_space = |s: &'a str| s.trim_start_matches(is_space);
    let rest = skip_stars(line);
    let head = rest.get(..name.len())?;
    if !head.eq_ignore_ascii_case(name) {
        return None;
    }
    let rest = skip_stars(skip_space(rest.get(name.len()..)?));
    let after = skip_space(rest).strip_prefix(':')?;
    if after.is_empty() {
        return None;
    }
    Some(skip_space(skip_stars(skip_space(after))))
}

/// The first word of `text`: a letter, then letters, digits, `_` or `-`. Lowercase. Emoji and marks are skipped.
pub(super) fn first_word(text: &str) -> String {
    let start = text.find(char::is_alphabetic);
    let word: String = text
        .get(start.unwrap_or(text.len())..)
        .unwrap_or_default()
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        .collect();
    word.to_lowercase()
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Midnight of the first `YYYY-MM-DD` in `text`, as UTC seconds minus `offset` (the local zone offset).
/// `None` when there is no such text or the date does not exist.
pub(super) fn first_date(text: &str, offset: i64) -> Option<i64> {
    let bytes = text.as_bytes();
    let at = (0..bytes.len().saturating_sub(9)).find(|&i| {
        let window = bytes.get(i..i + 10).unwrap_or_default();
        window.iter().enumerate().all(|(k, b)| if k == 4 || k == 7 { *b == b'-' } else { b.is_ascii_digit() })
    })?;
    let date = text.get(at..at + 10)?;
    let number = |from: usize, to: usize| date.get(from..to)?.parse::<i64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    Some(timefmt::epoch_secs(&format!("{date}T00:00:00"))? - offset)
}

/// What the head of one document says.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Head {
    pub status: String,
    pub updated: Option<i64>,
}

/// Reads the first [`HEAD_LINES`] lines. The first `Status:` line that holds a word sets the status.
/// A date on the status line, else an `Updated:` line, sets the date.
pub(super) fn scan_head(lines: &[String], offset: i64) -> Head {
    // no-mut: the fold carries the head forward
    lines.iter().take(HEAD_LINES).fold(Head::default(), |mut head, line| {
        if head.status.is_empty()
            && let Some(rest) = field(line, "status")
        {
            let rest = rest.trim();
            head.status = first_word(rest);
            head.updated = head.updated.or_else(|| first_date(rest, offset));
            return head;
        }
        if head.updated.is_none() {
            head.updated = field(line, "updated").and_then(|r| first_date(r, offset));
        }
        head
    })
}
