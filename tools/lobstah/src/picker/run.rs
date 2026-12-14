//! The run loop of the full picker (SPEC B2, B9). The terminal, the daemon and the clock are arguments, so a test
//! needs no terminal and no daemon. The guard restores the terminal on every return, including an error.

use std::error::Error;
use std::fmt;
use std::io;
use std::time::Duration;

use serde_json::Value;

use super::deep::{DEBOUNCE, arm, search, toggle as toggle_deep};
use super::delete::delete_row;
use super::keys::{Action, Decoded, Key, decode, step};
use super::markdown::History;
use super::preview::{Flow, Preview, Source, frame, step as preview_step};
use super::rename::{one_line, rename_row};
use super::render::{ENTER, render};
use super::state::State;
use super::tty::{ESCAPE_WAIT, Tty, enter_raw};

pub(super) type Failure = Box<dyn Error>;

/// What the loop needs from outside. `rpc` is for the later actions (rename, delete, deep search).
pub struct Deps<'a> {
    /// The clock, in epoch seconds.
    pub now: &'a dyn Fn() -> i64,
    pub rpc: &'a dyn Fn(&str, &Value) -> Result<Value, Failure>,
    pub color: bool,
}

/// Raw mode could not start. Nothing was drawn, so the caller uses the line selector (B2 rule 3).
#[derive(Debug)]
pub struct RawFailed(pub io::Error);

impl fmt::Display for RawFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot use raw mode: {}", self.0)
    }
}

impl Error for RawFailed {}

/// Runs the picker. Returns the index in `state.tasks` of the pick, or `None` for a cancel
/// (Esc, Ctrl-C, a stop signal or the end of input).
///
/// # Errors
///
/// Fails with [`RawFailed`] when raw mode cannot start, and with the terminal error on a read or write.
pub fn run<T: Tty>(tty: &mut T, state: State, deps: &Deps<'_>) -> Result<Option<usize>, Failure> {
    // no-mut: the guard is the terminal and writes through `&mut`
    let mut guard = enter_raw(tty).map_err(RawFailed)?;
    guard.write(ENTER.as_bytes())?;
    event_loop(&mut *guard, state, deps)
}

fn draw<T: Tty>(tty: &mut T, state: &State, deps: &Deps<'_>) -> Result<(), Failure> {
    let size = tty.size();
    Ok(tty.write(render(state, size, deps.color, (deps.now)()).as_bytes())?)
}

fn is_interrupt(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Interrupted
}

/// One chunk of input as keys. `None` is the end of input or a stop signal. A resize gives no keys.
/// A chunk that ends inside an escape sequence waits `ESCAPE_WAIT` for the rest (decision 3).
pub(super) fn read_keys<T: Tty>(tty: &mut T, first_wait: Option<Duration>) -> io::Result<Option<Vec<Key>>> {
    // no-mut: `read` fills the buffer
    let mut buf = [0u8; 16];
    let n = match tty.read(&mut buf, first_wait) {
        Ok(n) => n,
        Err(e) if is_interrupt(&e) => return Ok(Some(Vec::new())),
        Err(e) => return Err(e),
    };
    if n == 0 {
        // After a wait, no bytes means the pause ended; the caller sees no keys.
        return Ok(first_wait.map(|_| Vec::new()));
    }
    // no-mut: the bytes grow until the key is whole
    let mut bytes = buf.get(..n).unwrap_or_default().to_vec();
    // no-mut: set when the wait for more bytes ends
    let mut timed_out = false;
    loop {
        match decode(&bytes, timed_out) {
            Decoded::Keys(keys) => return Ok(Some(keys)),
            Decoded::NeedMore if timed_out => return Ok(Some(Vec::new())),
            Decoded::NeedMore => {
                let got = match tty.read(&mut buf, Some(ESCAPE_WAIT)) {
                    Ok(got) => got,
                    Err(e) if is_interrupt(&e) => 0,
                    Err(e) => return Err(e),
                };
                match buf.get(..got) {
                    Some(more) if got > 0 => bytes.extend_from_slice(more),
                    _ => timed_out = true,
                }
            }
        }
    }
}

fn event_loop<T: Tty>(tty: &mut T, state: State, deps: &Deps<'_>) -> Result<Option<usize>, Failure> {
    // no-mut: each key replaces the state
    let mut state = state;
    // no-mut: true from a change of the deep query until the search runs
    let mut due = false;
    draw(tty, &state, deps)?;
    loop {
        let Some(keys) = read_keys(tty, due.then_some(DEBOUNCE))? else { return Ok(None) };
        if due && keys.is_empty() {
            state = search(state, deps);
            due = false;
            draw(tty, &state, deps)?;
            continue;
        }
        let resized = tty.resized();
        for key in &keys {
            let scope = state.scope;
            let (next, action) = step(state, key);
            let retry = next.scope != scope || matches!(action, Action::QueryChanged | Action::ToggleDeep);
            state = next;
            state = match action {
                Action::Pick(i) => return Ok(Some(i)),
                Action::Cancel => return Ok(None),
                Action::None | Action::QueryChanged => state,
                Action::ToggleDeep => toggle_deep(state),
                Action::Preview(row) => match open_preview(&state, row, tty, deps)? {
                    Flow::Resume => return Ok(Some(row)),
                    Flow::Back | Flow::Stay => state,
                },
                Action::Rename(row) => rename_row(state, row, tty, deps)?,
                Action::Delete(row) => delete_row(state, row, tty, deps)?,
            };
            if retry {
                (state, due) = arm(state);
            }
        }
        if resized || !keys.is_empty() {
            draw(tty, &state, deps)?;
        }
    }
}

/// Space on a row: the preview pane (B7). Esc, Ctrl-C and Space go back to the list; Enter resumes the task.
fn open_preview<T: Tty>(state: &State, row: usize, tty: &mut T, deps: &Deps<'_>) -> Result<Flow, Failure> {
    let Some(item) = state.tasks.get(row) else { return Ok(Flow::Back) };
    let args = serde_json::json!({ "selector": item.id, "pane": true });
    let source = match (deps.rpc)("task.history", &args) {
        Ok(v) => Source::History(History::from_value(&v)),
        Err(e) => Source::Message(format!("could not load the history: {}", one_line(&e))),
    };
    let pane = Preview::new(&item.title, &item.short_id, source);
    let flow = preview_loop(tty, pane, deps.color)?;
    tty.write(b"\x1b[2J")?;
    Ok(flow)
}

fn preview_loop<T: Tty>(tty: &mut T, pane: Preview, color: bool) -> Result<Flow, Failure> {
    // no-mut: each key replaces the pane
    let mut pane = pane;
    tty.write(frame(&pane, tty.size(), color).as_bytes())?;
    loop {
        let Some(keys) = read_keys(tty, None)? else { return Ok(Flow::Back) };
        let resized = tty.resized();
        for key in &keys {
            let (next, flow) = preview_step(pane, key, tty.size());
            pane = next;
            if flow != Flow::Stay {
                return Ok(flow);
            }
        }
        if resized || !keys.is_empty() {
            tty.write(frame(&pane, tty.size(), color).as_bytes())?;
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod preview_tests;
