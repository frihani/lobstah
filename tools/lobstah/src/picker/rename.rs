//! Ctrl-R: rename the task under the cursor in place (B8). Enter saves, Esc and Ctrl-C leave with no call.
//! An empty or unchanged title makes no call. A daemon error shows one line and the edit stays open.

use serde_json::json;

use super::filter::{backspace, type_into};
use super::keys::Key;
use super::layout::{box_line, picker_width};
use super::markdown::strip_controls;
use super::render::{BRIGHT_WHITE, CLEAR_ALL, HOME};
use super::run::{Deps, Failure, read_keys};
use super::state::State;
use super::text::{BOLD, DIM, styled};
use super::tty::Tty;

/// The first line of an error, with control characters removed.
pub(super) fn one_line(e: &Failure) -> String {
    strip_controls(e.to_string().lines().next().unwrap_or_default())
}

fn draw<T: Tty>(tty: &mut T, short: &str, title: &str, note: &str, color: bool) -> Result<(), Failure> {
    let w = picker_width(usize::from(tty.size().0));
    let note_line = if note.is_empty() { String::new() } else { format!("{note}\r\n") };
    let head = styled(&format!("Rename {short}"), &[BOLD], color);
    let boxed = styled(&box_line(w, &format!("> {title}")), &[BOLD, BRIGHT_WHITE], color);
    let help = styled("enter: save · esc: cancel", &[DIM], color);
    let text = format!("{CLEAR_ALL}{HOME}{head}\r\n{}\r\n\r\n{boxed}\r\n\r\n{note_line}{help}\r\n", "─".repeat(w));
    Ok(tty.write(text.as_bytes())?)
}

fn leave<T: Tty>(state: State, tty: &mut T) -> Result<State, Failure> {
    tty.write(CLEAR_ALL.as_bytes())?;
    Ok(state)
}

/// Ctrl-R on a row: edit the title of `state.tasks[row]`. The list shows the new title after a save.
pub(super) fn rename_row<T: Tty>(state: State, row: usize, tty: &mut T, deps: &Deps<'_>) -> Result<State, Failure> {
    let Some(item) = state.tasks.get(row) else { return Ok(state) };
    let (id, short, old) = (item.id.clone(), item.short_id.clone(), item.title.clone());
    // no-mut: each key edits the title
    let mut title = old.clone();
    // no-mut: the last error line
    let mut note = String::new();
    draw(tty, &short, &title, &note, deps.color)?;
    loop {
        let Some(keys) = read_keys(tty, None)? else { return leave(state, tty) };
        for key in &keys {
            match key {
                Key::CtrlC | Key::Esc => return leave(state, tty),
                Key::Enter => {
                    let wanted = title.trim().to_owned();
                    if wanted.is_empty() || wanted == old {
                        return leave(state, tty);
                    }
                    match (deps.rpc)("task.rename", &json!({"selector": id, "title": wanted})) {
                        Ok(v) => {
                            let shown =
                                strip_controls(v["title"].as_str().unwrap_or(&wanted)).replace(['\n', '\t'], " ");
                            tty.write(CLEAR_ALL.as_bytes())?;
                            return Ok(state.with_title(row, &shown));
                        }
                        Err(e) => note = one_line(&e),
                    }
                }
                Key::Backspace => {
                    if let Some(t) = backspace(&title) {
                        title = t;
                    }
                }
                Key::Text(t) => title = type_into(&title, t.as_bytes()),
                _ => {}
            }
        }
        draw(tty, &short, &title, &note, deps.color)?;
    }
}

#[cfg(test)]
mod tests;
