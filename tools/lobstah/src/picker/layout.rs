//! Layout math for the list picker (SPEC B2 rules 7, 11, 13, 14, 19, 20). Pure. Counts are runes.

use super::text::truncate;

pub const MIN_WIDTH: usize = 40;
pub const DEFAULT_COLS: usize = 80;
pub const DEFAULT_ROWS: usize = 24;
const SEARCH_ROWS: usize = 3;
const RESULT_ROWS: usize = 2;
const FOOTER_ROWS: usize = 1;

/// Where everything goes in one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub width: usize,
    /// The rune budget of a title or meta line.
    pub title_max: usize,
    pub max_results: usize,
    pub show_footer: bool,
    /// The first row shown, and one past the last.
    pub start: usize,
    pub end: usize,
}

/// The box width from the terminal columns: 80 when zero, at least 40.
#[must_use]
pub fn picker_width(cols: usize) -> usize {
    let w = if cols == 0 { DEFAULT_COLS } else { cols };
    w.max(MIN_WIDTH)
}

/// `s` cut to `n` runes, or padded with spaces to `n` runes.
#[must_use]
pub fn pad_right(s: &str, n: usize) -> String {
    let cut: String = s.chars().take(n).collect();
    let short = n.saturating_sub(cut.chars().count());
    format!("{cut}{}", " ".repeat(short))
}

/// The top edge, exactly `w` runes for `w >= 5`, with a left label and an optional right label.
#[must_use]
pub fn top_border(w: usize, left: &str, right: &str) -> String {
    let inner = w.saturating_sub(2);
    let right_overhead = if right.is_empty() { 0 } else { 3 };
    let budget = inner.saturating_sub(3 + right_overhead + 1);
    let right = if right.chars().count() > budget { truncate(right, budget) } else { right.to_owned() };
    let remaining = budget.saturating_sub(right.chars().count());
    let left = if left.chars().count() > remaining { truncate(left, remaining) } else { left.to_owned() };
    let l = format!("─ {left} ");
    let r = if right.is_empty() { String::new() } else { format!(" {right} ─") };
    let fill = inner.saturating_sub(l.chars().count() + r.chars().count()).max(1);
    format!("╭{l}{}{r}╮", "─".repeat(fill))
}

#[must_use]
pub fn bottom_border(w: usize) -> String {
    format!("╰{}╯", "─".repeat(w.saturating_sub(2)))
}

/// One box row: `│ ` + content padded or cut to `w-4` runes + ` │`.
#[must_use]
pub fn box_line(w: usize, content: &str) -> String {
    format!("│ {} │", pad_right(content, w.saturating_sub(4)))
}

/// How many results fit and whether the footer fits. `rows` 0 means 24. Mirrors Go `pickerLayout`.
#[must_use]
pub fn picker_layout(rows: usize, results: usize) -> (usize, bool) {
    let rows = if rows == 0 { DEFAULT_ROWS } else { rows };
    let free = rows.saturating_sub(SEARCH_ROWS);
    if free < RESULT_ROWS {
        return (1, false);
    }
    let show_footer = free.saturating_sub(FOOTER_ROWS) >= RESULT_ROWS;
    let free = if show_footer { free - FOOTER_ROWS } else { free };
    let max = (free / RESULT_ROWS).max(1);
    (if results > 0 { max.min(results) } else { max }, show_footer)
}

/// The first row of the window. The cursor stays inside `[start, start + max)` when it is below `total`.
#[must_use]
pub fn window_start(cursor: usize, max: usize, total: usize) -> usize {
    if total <= max || max < 1 {
        return 0;
    }
    let start = cursor.saturating_sub(max / 2);
    if start + max > total { total - max } else { start }
}

#[must_use]
pub fn layout(size: (u16, u16), results: usize, cursor: usize) -> Layout {
    let width = picker_width(usize::from(size.0));
    let (max_results, show_footer) = picker_layout(usize::from(size.1), results);
    let start = window_start(cursor, max_results, results);
    Layout {
        width,
        title_max: width.saturating_sub(4).max(1),
        max_results,
        show_footer,
        start,
        end: (start + max_results).min(results),
    }
}

/// True when a side preview pane has room. Go draws the preview full screen, so this is a new rule:
/// at least 100 columns and 12 rows. The preview unit may change it.
#[must_use]
pub fn preview_fits(size: (u16, u16)) -> bool {
    size.0 >= 100 && size.1 >= 12
}

#[cfg(test)]
mod tests;
