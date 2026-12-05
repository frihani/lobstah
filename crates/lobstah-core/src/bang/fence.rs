//! Fence rules for the `! command` parser.
//!
//! 1. A line opens a fence when, after its leading whitespace and any list markers, it starts with a run of
//!    3 or more backticks, or 3 or more tildes. The rest of the line is the info string.
//! 2. The fence is a shell fence only when the opener has 0 to 3 leading spaces, no list marker, and an info
//!    string that is empty or starts with a word of `SHELL_FENCES`. A line in a shell fence counts only when it
//!    starts with `! ` at column 0. Every other fence is of unknown kind: nothing inside it counts.
//! 3. A fence closes at a line that, after its leading whitespace, is a run of the same character at least as
//!    long as the opener, then only spaces or tabs. The line may be indented at most 3 columns more than the
//!    opener's run (a tab counts 4). Any other line is content, also a line that looks like an opener.
//! 4. An unclosed fence runs to the end of the reply.
//! 5. A fence line met while a command waits for a continuation drops the command. The line is then read as
//!    usual, so it still opens or closes the fence.
//!
//! The info string of a backtick opener may hold a backtick. That line still opens a fence: when in doubt, offer nothing.

use super::{SHELL_FENCES, indent, strip_lists};

/// An open fence.
#[derive(Clone, Copy)]
pub(super) struct Fence {
    mark: char,
    len: usize,
    /// Columns before the run, with list markers.
    base: usize,
    /// Whether a `! ` line at column 0 may count.
    pub(super) shell: bool,
}

fn width(prefix: &str) -> usize {
    prefix.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

/// The fence character and the run length at the start of `text`, for a run of 3 or more.
fn run(text: &str) -> Option<(char, usize)> {
    let mark = text.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = text.chars().take_while(|c| *c == mark).count();
    (len >= 3).then_some((mark, len))
}

impl Fence {
    /// The fence this line opens, if any.
    pub(super) fn opener(line: &str) -> Option<Self> {
        let rest = strip_lists(line);
        let (mark, len) = run(rest)?;
        let prefix = line.get(..line.len() - rest.len())?;
        let plain = prefix.len() <= 3 && prefix.bytes().all(|b| b == b' ');
        let lang = rest.get(len..)?.split_whitespace().next().unwrap_or("");
        let known = lang.is_empty() || SHELL_FENCES.iter().any(|f| f.eq_ignore_ascii_case(lang));
        Some(Self { mark, len, base: width(prefix), shell: plain && known })
    }

    /// Whether this line closes the fence.
    pub(super) fn closes(self, line: &str) -> bool {
        let text = indent(line);
        let Some((mark, len)) = run(text) else { return false };
        let lead = line.get(..line.len() - text.len()).map_or(usize::MAX, width);
        let tail = text.get(len..).unwrap_or("x");
        mark == self.mark && len >= self.len && lead <= self.base + 3 && tail.chars().all(|c| c == ' ' || c == '\t')
    }
}

/// Whether `line` opens a fence, or closes `open`.
pub(super) fn is_fence_line(line: &str, open: Option<Fence>) -> bool {
    Fence::opener(line).is_some() || open.is_some_and(|f| f.closes(line))
}
