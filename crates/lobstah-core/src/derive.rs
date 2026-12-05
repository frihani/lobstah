//! The title a first prompt gives a task (spec section 20). Pure rules, no IO.

use alloc::string::String;
use alloc::vec::Vec;

use crate::naming;

/// Fewest characters a first sentence needs to be used alone (spec section 20, step 3).
const SENTENCE_MIN: usize = 12;

/// Longest slice of a prompt that `lobstah hook` sends to the daemon, in bytes.
pub const PROMPT_MAX_BYTES: usize = 4096;

/// Turns a first prompt into a title. `None` when nothing is left, such as an empty prompt or only marks.
pub fn derive_title(prompt: &str) -> Option<String> {
    if is_slash_command(prompt) {
        return None;
    }
    let paragraph = first_paragraph(prompt);
    let sentence = first_sentence(&paragraph);
    let use_sentence = strip_markdown(sentence).trim().chars().count() >= SENTENCE_MIN;
    let chosen = if use_sentence { sentence } else { paragraph.as_str() };
    let title = naming::clean_title(&strip_markdown(chosen));
    let is_mark = |c: char| matches!(c, '*' | '_' | '#' | '>' | '-' | '+' | '`' | ' ');
    let only_marks = title.chars().all(is_mark);
    (!only_marks).then_some(title) // an empty title is only marks too
}

/// True when the first token is a Claude Code slash command such as `/clear` or `/retitle foo`.
///
/// The first non-space character is `/`, a letter follows, and the first token has no second `/`.
/// A path such as `/home/dev/x is broken` has a second `/`. `/ foo` has no letter. Both name the task.
/// A one-segment path such as `/tmp is full` reads as a command.
#[must_use]
pub fn is_slash_command(prompt: &str) -> bool {
    let token = prompt.split_whitespace().next().unwrap_or_default();
    token.strip_prefix('/').is_some_and(|name| name.starts_with(|c: char| c.is_alphabetic()) && !name.contains('/'))
}

/// The longest prefix of `text` that is at most `max` bytes and ends on a character boundary.
pub fn bounded(text: &str, max: usize) -> &str {
    let end = (0..=max.min(text.len())).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
    text.get(..end).unwrap_or_default()
}

/// The lines up to the first blank line, after leading blank lines.
fn first_paragraph(text: &str) -> String {
    let lines: Vec<&str> =
        text.lines().skip_while(|l| l.trim().is_empty()).take_while(|l| !l.trim().is_empty()).collect();
    lines.join("\n")
}

fn is_end(c: char) -> bool {
    matches!(c, '.' | '?' | '!')
}

/// The text up to the first `.`, `?` or `!` run that is followed by a space or the end.
fn first_sentence(text: &str) -> &str {
    let mut chars = text.char_indices().peekable(); // no-mut: peeking advances the iterator
    while let Some((i, c)) = chars.next() {
        if !is_end(c) {
            continue;
        }
        let mut end = i + c.len_utf8(); // no-mut: the sentence end moves along the run
        while let Some(&(j, next)) = chars.peek() {
            if !is_end(next) {
                break;
            }
            end = j + next.len_utf8();
            chars.next();
        }
        if text.get(end..).and_then(|rest| rest.chars().next()).is_none_or(char::is_whitespace) {
            return text.get(..end).unwrap_or(text);
        }
    }
    text
}

/// Characters after which an emphasis mark may open, and before which one may close.
const OPENERS: &str = "([{\"'";
const CLOSERS: &str = ",;:!?.)]}\"'";

/// A run of one or two `*` or `_` characters, and whether it can open or close emphasis.
struct Mark {
    at: usize,
    len: usize,
    ch: char,
    open: bool,
    close: bool,
}

/// Removes paired inline-code ticks, paired emphasis marks, and heading, quote and bullet marks at the
/// start of a line. A mark that does not wrap text as markdown does stays.
fn strip_markdown(text: &str) -> String {
    let flat = drop_code_ticks(text);
    let lines: Vec<&str> = flat.lines().map(line_body).collect();
    drop_emphasis(&lines.join("\n"))
}

/// Removes ticks in pairs. An odd last tick stays. A fence of three ticks becomes a space.
fn drop_code_ticks(text: &str) -> String {
    let flat = text.replace("```", " ");
    let total = flat.matches('`').count();
    let drop = total - total % 2;
    flat.chars()
        .scan(0_usize, |seen, c| {
            if c != '`' {
                return Some(Some(c));
            }
            *seen += 1;
            Some((*seen > drop).then_some(c))
        })
        .flatten()
        .collect()
}

fn opens(before: Option<char>, next: Option<char>) -> bool {
    before.is_none_or(|b| b.is_whitespace() || OPENERS.contains(b)) && next.is_some_and(|n| !n.is_whitespace())
}

fn closes(before: Option<char>, after: &[char]) -> bool {
    let end_ok = match after.first() {
        None => true,
        Some(c) if c.is_whitespace() => true,
        Some(c) => CLOSERS.contains(*c) && after.get(1).is_none_or(|n| n.is_whitespace() || CLOSERS.contains(*n)),
    };
    before.is_some_and(|b| !b.is_whitespace()) && end_ok
}

fn marks(chars: &[char]) -> Vec<Mark> {
    let mut found = Vec::new(); // no-mut: collects marks while scanning
    let mut at = 0; // no-mut: the scan position jumps over a run
    while let Some(&ch) = chars.get(at) {
        let len = chars.get(at..).unwrap_or_default().iter().take_while(|&&c| c == ch).count();
        if matches!(ch, '*' | '_') && len <= 2 {
            let before = at.checked_sub(1).and_then(|i| chars.get(i)).copied();
            let after = chars.get(at + len..).unwrap_or_default();
            found.push(Mark { at, len, ch, open: opens(before, after.first().copied()), close: closes(before, after) });
        }
        at += len;
    }
    found
}

/// The (start, length) of every mark that has a partner of the same kind.
fn pairs(marks: &[Mark]) -> Vec<(usize, usize)> {
    let mut open: Vec<&Mark> = Vec::new(); // no-mut: a stack of marks waiting for a partner
    let mut out = Vec::new(); // no-mut: collects removed ranges
    for m in marks {
        let partner = if m.close { open.iter().rposition(|o| o.ch == m.ch && o.len == m.len) } else { None };
        if let Some(p) = partner {
            out.extend(open.get(p).map(|o| (o.at, o.len)));
            out.push((m.at, m.len));
            open.truncate(p);
        } else if m.open {
            open.push(m);
        }
    }
    out
}

fn drop_emphasis(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let gone = pairs(&marks(&chars));
    let keep = |i: usize| !gone.iter().any(|&(at, len)| i >= at && i < at + len);
    chars.iter().enumerate().filter(|&(i, _)| keep(i)).map(|(_, &c)| c).collect()
}

/// A line without its leading heading, quote and bullet marks. Each needs a space or the line end after it.
fn line_body(line: &str) -> &str {
    let mut body = line.trim(); // no-mut: strips one mark per pass until none is left
    while let Some(rest) = line_mark(body) {
        body = rest.trim_start();
    }
    body
}

fn line_mark(body: &str) -> Option<&str> {
    let after = |rest: &'_ str| rest.is_empty() || rest.starts_with(char::is_whitespace);
    let hashes = body.chars().take_while(|&c| c == '#').count();
    let heading = body.get(hashes..).filter(|r| (1..=6).contains(&hashes) && after(r));
    heading.or_else(|| ['>', '-', '*', '+'].iter().find_map(|&m| body.strip_prefix(m).filter(|r| after(r))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(prompt: &str) -> String {
        derive_title(prompt).unwrap_or_default()
    }

    #[test]
    fn a_long_enough_first_sentence_is_the_title() {
        assert_eq!(t("Fix the login bug. Then add tests for it."), "Fix the login bug.");
    }

    #[test]
    fn a_short_first_sentence_keeps_the_whole_paragraph() {
        assert_eq!(t("Fix it. Then add tests."), "Fix it. Then add tests.");
    }

    #[test]
    fn only_the_first_paragraph_counts() {
        assert_eq!(t("\n\n  first line\nsecond line\n\nother paragraph"), "first line second line");
    }

    #[test]
    fn a_dot_inside_a_number_or_name_does_not_end_the_sentence() {
        assert_eq!(
            t("Bump to 3.5 in config.yaml please, then ship it"),
            "Bump to 3.5 in config.yaml please, then ship it"
        );
    }

    #[test]
    fn markdown_marks_are_removed() {
        assert_eq!(t("## **Fix** the `parse_args` bug"), "Fix the parse_args bug");
        assert_eq!(t("- item one is here\n- item two"), "item one is here item two");
    }

    #[test]
    fn whitespace_or_marks_only_give_no_title() {
        assert_eq!(derive_title(""), None);
        assert_eq!(derive_title("  \n\t \n"), None);
        assert_eq!(derive_title("```\n**\n"), None);
        assert_eq!(derive_title("# > * "), None);
        assert_eq!(derive_title("** **"), None);
        assert_eq!(derive_title("__ __"), None);
        assert_eq!(derive_title("-- --"), None);
        assert_eq!(derive_title("*** ***"), None);
    }

    #[test]
    fn marks_that_are_not_formatting_stay() {
        assert_eq!(t("a*b"), "a*b");
        assert_eq!(t("fix __init__.py"), "fix __init__.py");
        assert_eq!(t("src/**/*.rs"), "src/**/*.rs");
        assert_eq!(t("#42 login broken"), "#42 login broken");
        assert_eq!(t("2 * 3 * 4"), "2 * 3 * 4");
        assert_eq!(t("snake_case_name and _private"), "snake_case_name and _private");
        assert_eq!(t("*unclosed"), "*unclosed");
        assert_eq!(t("C# and F# code"), "C# and F# code");
        assert_eq!(t("issue #7 again"), "issue #7 again");
    }

    #[test]
    fn formatting_marks_are_removed() {
        assert_eq!(t("## Heading"), "Heading");
        assert_eq!(t("**bold** and *it* and __under__"), "bold and it and under");
        assert_eq!(t("use `cargo test` now"), "use cargo test now");
        assert_eq!(t("use `cargo test now"), "use `cargo test now");
    }

    #[test]
    fn a_slash_command_names_nothing() {
        assert_eq!(derive_title("/retitle foo"), None);
        for p in ["/clear", "  /model opus", "\n/retitle foo\nbar", "/plugin:cmd x", "/é"] {
            assert_eq!(derive_title(p), None, "{p}");
        }
    }

    #[test]
    fn a_path_or_lone_slash_still_names_the_task() {
        assert_eq!(t("/home/dev/x is broken"), "/home/dev/x is broken");
        assert_eq!(t("/ foo bar baz"), "/ foo bar baz");
        assert_eq!(t("/1 item"), "/1 item");
        assert_eq!(t("x /clear"), "x /clear");
        assert!(!is_slash_command(""));
    }

    #[test]
    fn the_title_is_capped_at_72_characters_not_bytes() {
        let long = "é".repeat(100);
        let got = t(&long);
        assert_eq!(got.chars().count(), 72);
        assert!(got.chars().all(|c| c == 'é'));
    }

    #[test]
    fn a_very_long_single_word_is_cut_at_72() {
        assert_eq!(t(&"w".repeat(500)).len(), 72);
    }

    #[test]
    fn non_ascii_text_stays_whole() {
        assert_eq!(t("Исправить ошибку входа. Потом тесты."), "Исправить ошибку входа.");
        assert_eq!(t("日本語のタイトル"), "日本語のタイトル");
    }

    #[test]
    fn the_slug_of_a_derived_title_is_lower_dashed_and_capped() {
        assert_eq!(naming::slug(&t("Fix the Login Bug!! Now"), "abc123"), "fix-the-login-bug");
        let slug = naming::slug(&t(&"ab ".repeat(60)), "abc123");
        assert!(slug.chars().count() <= 48 && !slug.ends_with('-'));
    }

    #[test]
    fn a_taken_slug_gets_the_short_id() {
        assert_eq!(naming::unique_slug("fix", "abc123", &["fix"]), "fix-abc123");
    }

    #[test]
    fn bounded_cuts_on_a_character_boundary() {
        assert_eq!(bounded("abcdef", 3), "abc");
        assert_eq!(bounded("aéb", 2), "a");
        assert_eq!(bounded("aéb", 3), "aé");
        assert_eq!(bounded("short", 100), "short");
    }
}
