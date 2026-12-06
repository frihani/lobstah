//! The `! command` lines in one assistant reply (spec section 69). Pure rules, no IO.
//!
//! The Go original read a line that starts with `! `, removed one pair of wrapping backticks and joined
//! a line that ends in a backslash. It missed a line in a list item. It set no length cap.
//! This parser is stricter: when a line is in doubt, it offers nothing. A later slice pastes the result into a shell.

use alloc::string::String;
use alloc::vec::Vec;

mod fence;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_fence;

use fence::Fence;

/// Most bytes of a reply the daemon keeps. `lobstah hook` cuts the text to this size.
pub const REPLY_MAX_BYTES: usize = 65536;

/// `reply` cut to [`REPLY_MAX_BYTES`] bytes on a character boundary.
#[must_use]
pub fn bounded_reply(reply: &str) -> &str {
    crate::derive::bounded(reply, REPLY_MAX_BYTES)
}

/// Longest command the parser returns, in bytes.
pub const MAX_COMMAND_BYTES: usize = 1000;

/// Fence info strings that may hold shell lines. An empty info string does not count, and neither does `text`.
pub const SHELL_FENCES: [&str; 5] = ["sh", "bash", "zsh", "shell", "console"];

/// A list marker at the start of `text`, and the text after it.
fn list_marker(text: &str) -> Option<&str> {
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = text.strip_prefix(bullet) {
            return Some(rest);
        }
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let after = text.get(digits..).filter(|_| (1..=9).contains(&digits))?;
    after.strip_prefix(". ").or_else(|| after.strip_prefix(") "))
}

fn indent(text: &str) -> &str {
    text.trim_start_matches([' ', '\t'])
}

/// The line without indent and list markers at its start. A quote mark stays, so a quoted line never matches.
fn strip_lists(line: &str) -> &str {
    let mut rest = indent(line); // no-mut: the marks come off one by one
    while let Some(next) = list_marker(rest) {
        rest = indent(next);
    }
    rest
}

/// The inside of `text` when all of it is one backtick span. Else `None`.
fn one_span(text: &str) -> Option<&str> {
    let open = text.bytes().take_while(|b| *b == b'`').count();
    let close = text.bytes().rev().take_while(|b| *b == b'`').count();
    let inner = text.get(open..text.len().checked_sub(close)?)?;
    if open == 0 || open != close || inner.is_empty() {
        return None;
    }
    let mut run = 0; // no-mut: counts one backtick run at a time
    for b in inner.bytes().chain(core::iter::once(b'x')) {
        if b == b'`' {
            run += 1;
        } else {
            if run == open {
                return None;
            }
            run = 0;
        }
    }
    Some(inner)
}

/// Where a command line came from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    /// A plain line: a backslash joins the next line.
    Line,
    /// A backtick span: a line that holds it only, so nothing joins.
    Span,
}

/// The text after `! ` when the line is a command line outside a fence.
fn bang_outside(line: &str) -> Option<(&str, Source)> {
    let content = strip_lists(line);
    match one_span(content.trim_end_matches(' ')) {
        Some(inner) => Some((indent(inner).strip_prefix("! ")?, Source::Span)),
        None => Some((content.strip_prefix("! ")?, Source::Line)),
    }
}

fn is_bang(line: &str, in_fence: bool) -> bool {
    if in_fence { line.starts_with("! ") } else { bang_outside(line).is_some() }
}

/// Where the text so far stands in shell quotes.
#[derive(Clone, Copy, PartialEq)]
enum Quote {
    Outside,
    Single,
    Double,
}

/// The quote state after `text`, which starts in state `start`. A backslash escapes the next character
/// outside quotes and inside double quotes. Nothing escapes inside single quotes.
fn scan(text: &str, start: Quote) -> Quote {
    let mut state = start; // no-mut: one pass over the text
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        state = match (state, c) {
            (Quote::Single, '\'') | (Quote::Double, '"') => Quote::Outside,
            (Quote::Outside, '\'') => Quote::Single,
            (Quote::Outside, '"') => Quote::Double,
            (Quote::Outside | Quote::Double, '\\') => {
                chars.next();
                state
            }
            _ => state,
        };
    }
    state
}

fn odd_backslashes(text: &str) -> bool {
    text.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1
}

/// One line of a command: its text and whether a backslash continues it. `None` when a space follows a backslash.
fn piece(raw: &str) -> Option<(&str, bool)> {
    if odd_backslashes(raw) {
        return Some((raw, true));
    }
    let text = raw.trim_end_matches(' ');
    if odd_backslashes(text) { None } else { Some((text, false)) }
}

/// The continuation line as text, and whether it had leading space. `None` for a quote or a list item.
fn continuation(line: &str) -> Option<(&str, bool)> {
    let text = indent(line);
    let lead = text.len() != line.len();
    if text.starts_with('>') || list_marker(text).is_some() { None } else { Some((text, lead)) }
}

/// The full command that starts with `first`, and the next line to scan. `None` drops the command.
///
/// A backslash at the end joins the next line: the backslash and the newline go, no space is added. Bash does the
/// same outside quotes. Leading space of the next line becomes one space, unless the command already ends in a
/// space. A missing, blank, fence, `! `, quote or list line drops the command. So does a join inside an open `'`
/// or `"` (bash keeps the newline there) and a command that ends with an open quote, also on one line.
fn join<'a>(
    first: &'a str,
    lines: &[&'a str],
    from: usize,
    source: Source,
    open: Option<Fence>,
) -> (Option<String>, usize) {
    let mut at = from; // no-mut: the scan moves past each joined line
    let Some((mut text, mut goes)) = piece(first.trim_start_matches(' ')) else { return (None, at) }; // no-mut: next line replaces both
    let mut command = String::new(); // no-mut: continuation lines are appended
    let mut quote = Quote::Outside; // no-mut: each piece moves the quote state
    loop {
        let body = if goes { text.strip_suffix('\\').unwrap_or(text) } else { text };
        quote = scan(body, quote);
        command.push_str(body);
        if !goes {
            return ((quote == Quote::Outside).then_some(command), at);
        }
        let next = lines.get(at).copied().unwrap_or("");
        let step = continuation(next).filter(|_| {
            source != Source::Span
                && quote == Quote::Outside
                && at < lines.len()
                && !next.trim().is_empty()
                && !fence::is_fence_line(next, open)
                && !is_bang(next, open.is_some())
                && command.len() <= MAX_COMMAND_BYTES * 2
        });
        let Some((rest, lead)) = step else { return (None, at) };
        at += 1;
        if lead && !command.ends_with(' ') {
            command.push(' ');
        }
        match piece(rest) {
            Some((t, g)) => (text, goes) = (t, g),
            None => return (None, at),
        }
    }
}

fn invisible(c: char) -> bool {
    matches!(u32::from(c),
        0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F
        | 0x202A..=0x202E | 0x2060..=0x206F | 0x2800 | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF9..=0xFFFC
        | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// A command is plain text: no control character, no tab, no space but the plain one, no invisible character.
fn allowed(command: &str) -> bool {
    !command.is_empty()
        && command.len() <= MAX_COMMAND_BYTES
        && command.chars().all(|c| !c.is_control() && (c == ' ' || !c.is_whitespace()) && !invisible(c))
}

/// Whether `text` may be sent as a command: [`allowed`], and no dangling backslash at its end.
fn plain_text(text: &str) -> bool {
    allowed(text) && !odd_backslashes(text)
}

/// Whether a command typed by the owner passes the rules of an offered command, and its quotes are balanced.
/// A trailing odd run of backslashes fails too: the parser never offers it.
#[must_use]
pub fn typed_command_ok(text: &str) -> bool {
    plain_text(text) && scan(text, Quote::Outside) == Quote::Outside
}

/// The commands in `reply`, in order. A repeat stays. Work is linear in the reply size.
///
/// Outside a fence, a line counts when, after indent and list markers, it starts with `! ` (a plain space) or is
/// exactly one backtick span that does. A block quote line never counts. Inside a shell fence (see `fence`), a line
/// counts only when it starts with `! ` at its first column. Inside any other fence nothing counts.
/// A shell fence names a word of [`SHELL_FENCES`]: an empty info string is not one.
/// A command with an open quote at its end is dropped. A command that is empty, longer than [`MAX_COMMAND_BYTES`],
/// or holds a control character, a tab, a no-break or other special space, or an invisible character is dropped.
#[must_use]
pub fn bang_commands(reply: &str) -> Vec<String> {
    let lines: Vec<&str> = reply.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let mut found = Vec::new(); // no-mut: collects commands while scanning
    let mut at = 0; // no-mut: a joined line moves the scan past its parts
    let mut fence: Option<Fence> = None; // no-mut: the scan opens and closes fences
    while let Some(line) = lines.get(at).copied() {
        at += 1;
        let (body, source) = match fence {
            Some(open) if open.closes(line) => {
                fence = None;
                continue;
            }
            Some(open) => match line.strip_prefix("! ").filter(|_| open.shell) {
                Some(body) => (body, Source::Line),
                None => continue,
            },
            None => {
                if let Some(open) = Fence::opener(line) {
                    fence = Some(open);
                    continue;
                }
                match bang_outside(line) {
                    Some(found) => found,
                    None => continue,
                }
            }
        };
        let (command, next) = join(body, &lines, at, source, fence);
        at = next;
        if let Some(command) = command.filter(|c| allowed(c)) {
            found.push(command);
        }
    }
    found
}
