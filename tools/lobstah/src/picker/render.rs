//! The list frame (SPEC B2 rules 10 to 22). One `String`, built as Go `renderTaskList` writes it.
//! Pure: color, size and the time are arguments. Lines are joined by `\r\n` because raw mode clears `OPOST`.

use super::layout::{bottom_border, box_line, layout, top_border};
use super::marked::render_marked;
use super::state::{Item, State};
use super::text::{BOLD, DIM, age, runtime_label, styled, truncate};

pub const CYAN: &str = "\x1b[36m";
pub const BRIGHT_WHITE: &str = "\x1b[97m";
pub const HOME: &str = "\x1b[H";
pub const ERASE_LINE: &str = "\x1b[2K";
pub const ERASE_BELOW: &str = "\x1b[J";
/// Written before a full redraw after a preview, rename or delete.
pub const CLEAR_ALL: &str = "\x1b[2J";
/// Alternate screen on, cursor hidden. `tty::RESTORE` undoes it.
pub const ENTER: &str = "\x1b[?1049h\x1b[?25l";

/// The key hint line (taskpicker.go:733).
#[must_use]
pub fn footer(state: &State) -> String {
    let deep = state.deep.on;
    let hint = match (deep, state.list_focused) {
        (true, true) => "Ctrl+F title filter · Ctrl+A all · Space preview · Ctrl+R rename · Ctrl+D delete · Esc cancel",
        (true, false) => "Type to search contents · Ctrl+F title filter · Enter to select · Esc to cancel",
        (false, true) => "Ctrl+F deep search · Ctrl+A all · Space preview · Ctrl+R rename · Ctrl+D delete · Esc cancel",
        (false, false) => "Type to search titles · Ctrl+F deep search · Enter to select · Esc to cancel",
    };
    if deep && !state.deep.status.is_empty() { format!("{} · {hint}", state.deep.status) } else { hint.to_owned() }
}

fn position(state: &State) -> String {
    let scope = if state.scope_all() { "all" } else { "open" };
    let scope = if state.deep.on { format!("{scope} · deep") } else { scope.to_owned() };
    let at = if state.visible.is_empty() { 0 } else { state.cursor + 1 };
    format!("{at} of {} · {scope}", state.visible.len())
}

fn status_line(state: &State) -> &'static str {
    let blank_query = state.query.trim().is_empty();
    match (state.deep.on, state.deep.searching, blank_query) {
        (true, true, _) => "  searching...",
        (true, false, false) => "  no match in any task's turns or documents",
        _ => "  no matches",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Cursor,
    Plain,
}

fn row_lines(t: &Item, snippet: Option<&String>, mark: Mark, title_max: usize, now: i64, color: bool) -> [String; 2] {
    let title = truncate(&t.title, title_max);
    let first = if mark == Mark::Cursor {
        format!("{}{}", styled("❯ ", &[BOLD, CYAN], color), styled(&title, &[BOLD], color))
    } else {
        format!("  {title}")
    };
    let second = match snippet.filter(|s| !s.is_empty()) {
        Some(s) => {
            let head = format!("{} · ", t.short_id);
            let room = title_max.saturating_sub(head.len());
            format!("{}{}", styled(&format!("  {head}"), &[DIM], color), render_marked(s, room, &[DIM], color))
        }
        None => {
            let label = runtime_label(&t.runtime, t.tmux_alive, t.attached);
            let meta = format!("{} · {} · {label} · {}", t.short_id, t.turn, age(t.activity, now));
            styled(&format!("  {}", truncate(&meta, title_max)), &[DIM], color)
        }
    };
    [first, second]
}

/// One frame: home, the lines each led by an erase-line and joined by `\r\n`, then erase-below.
/// `size` is (columns, rows). `now` is epoch seconds.
#[must_use]
pub fn render(state: &State, size: (u16, u16), color: bool, now: i64) -> String {
    let lay = layout(size, state.visible.len(), state.cursor);
    let w = lay.width;
    let top = top_border(w, &state.prompt, &position(state));
    let input = box_line(w, &format!("> {}", state.query));
    let bottom = bottom_border(w);
    let head: Vec<String> = if state.list_focused {
        vec![styled(&top, &[DIM], color), input, styled(&bottom, &[DIM], color)]
    } else {
        let style = [BOLD, BRIGHT_WHITE];
        vec![styled(&top, &style, color), styled(&input, &style, color), styled(&bottom, &style, color)]
    };
    let body: Vec<String> = if state.visible.is_empty() {
        vec![styled(status_line(state), &[DIM], color)]
    } else {
        let snippets = state.snippets();
        let window = state.visible.get(lay.start..lay.end).unwrap_or_default();
        window
            .iter()
            .enumerate()
            .filter_map(|(off, &idx)| {
                let row = lay.start + off;
                let mark = if row == state.cursor { Mark::Cursor } else { Mark::Plain };
                state.tasks.get(idx).map(|t| row_lines(t, snippets.get(row), mark, lay.title_max, now, color))
            })
            .flatten()
            .collect()
    };
    let foot: Vec<String> = if lay.show_footer {
        vec![styled(&format!("  {}", truncate(&footer(state), w.saturating_sub(2))), &[DIM], color)]
    } else {
        Vec::new()
    };
    let lines: Vec<String> = head.into_iter().chain(body).chain(foot).map(|l| format!("{ERASE_LINE}{l}")).collect();
    format!("{HOME}{}{ERASE_BELOW}", lines.join("\r\n"))
}

#[cfg(test)]
mod tests;
