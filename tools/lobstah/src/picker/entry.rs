//! Opens the full picker for a command on a terminal, and the line selector everywhere else (SPEC B2 rule 3).
//! The daemon, the terminal and the clock are arguments. `pick_on_terminal` is the thin entry that reads
//! the environment and opens the real terminal.

use std::error::Error;
use std::io::{Read, Write};

use serde_json::{Value, json};

use super::filter::{Scope, in_scope};
use super::markdown::strip_controls;
use super::run::{Deps, RawFailed, run};
use super::select::{Pick, now_secs, pick_task};
use super::state::{Item, State};
use super::text::color_enabled;
use super::tty::{StdTty, Tty};
use crate::timefmt;

type Failure = Box<dyn Error>;
type Rpc<'a> = &'a dyn Fn(&str, &Value) -> Result<Value, Failure>;

fn field<'a>(t: &'a Value, key: &str) -> &'a str {
    t[key].as_str().unwrap_or("")
}

/// A daemon string with control characters and escape sequences removed. Newline and tab become one space.
fn clean(t: &Value, key: &str) -> String {
    strip_controls(field(t, key)).replace(['\n', '\t'], " ")
}

/// The picker row of one `task.list` entry. Each daemon string is cleaned here, once. Rust has no attached count, so it is 0.
fn item(t: &Value, now: i64) -> Item {
    let updated_at = clean(t, "updated_at");
    Item {
        id: field(t, "id").to_owned(),
        short_id: clean(t, "short_id"),
        title: clean(t, "title"),
        slug: clean(t, "slug"),
        lifecycle: clean(t, "lifecycle").to_lowercase(),
        turn: clean(t, "turn"),
        runtime: clean(t, "runtime"),
        tmux_alive: t["tmux_alive"].as_bool() == Some(true),
        attached: 0,
        activity: timefmt::epoch_secs(&updated_at).unwrap_or(now),
        updated_at,
    }
}

/// The tasks to pick from: every task, and an error with `empty` when none is in the scope of the command (B2 rule 2).
fn load(rpc: Rpc<'_>, include_done: bool, empty: &str) -> Result<Vec<Value>, Failure> {
    let listed = rpc("task.list", &json!({"all": true}))?;
    let tasks: Vec<Value> = listed["tasks"].as_array().cloned().unwrap_or_default();
    let scope = if include_done { Scope::ByActivityWithDone } else { Scope::Open };
    if tasks.iter().any(|t| in_scope(&field(t, "lifecycle").to_lowercase(), scope)) {
        Ok(tasks)
    } else {
        Err(empty.into())
    }
}

/// Whether the command uses the full picker, and whether its Ctrl-A may show done tasks (decision 2).
fn full(kind: Pick) -> Option<bool> {
    match kind {
        Pick::Attach | Pick::Delete => Some(true),
        Pick::Stop | Pick::Esc => Some(false),
        Pick::Done | Pick::Archive | Pick::Reopen => None,
    }
}

/// Picks one task. With a terminal it runs the full picker, else (or when raw mode fails) the line selector.
/// `None` is a cancel: print nothing and exit 0.
///
/// # Errors
///
/// Fails with the empty-list text of the command, and with the daemon, input or terminal error.
pub fn pick_full<T: Tty>(
    kind: Pick,
    rpc: Rpc<'_>,
    (input, out): (&mut impl Read, &mut impl Write),
    term: Option<T>,
    (now, color): (&dyn Fn() -> i64, bool),
) -> Result<Option<Value>, Failure> {
    // no-mut: the picker reads and restores the terminal through `&mut`
    let (Some(include_done), Some(mut tty)) = (full(kind), term) else {
        return pick_task(kind, rpc, input, out, now(), "");
    };
    let tasks = load(rpc, include_done, kind.empty())?;
    let rows: Vec<Item> = tasks.iter().map(|t| item(t, now())).collect();
    let deps = Deps { now, rpc, color };
    match run(&mut tty, State::new(kind.prompt(), rows, include_done), &deps) {
        Ok(picked) => Ok(picked.and_then(|i| tasks.get(i).cloned())),
        Err(e) if e.is::<RawFailed>() => pick_task(kind, rpc, input, out, now(), ""),
        Err(e) => Err(e),
    }
}

/// [`pick_full`] on the process terminal. This is the one place that reads `NO_COLOR` and the clock.
///
/// # Errors
///
/// As [`pick_full`].
pub fn pick_on_terminal(
    kind: Pick,
    rpc: Rpc<'_>,
    io: (&mut impl Read, &mut impl Write),
) -> Result<Option<Value>, Failure> {
    pick_opened(kind, rpc, io, StdTty::open)
}

/// Like [`pick_on_terminal`], with the terminal opened by `open`. A test passes a fake.
///
/// # Errors
///
/// As [`pick_full`].
pub fn pick_opened<T: Tty>(
    kind: Pick,
    rpc: Rpc<'_>,
    io: (&mut impl Read, &mut impl Write),
    open: impl FnOnce() -> Option<T>,
) -> Result<Option<Value>, Failure> {
    let color = color_enabled(std::env::var("NO_COLOR").ok().as_deref());
    pick_full(kind, rpc, io, open(), (&now_secs, color))
}

#[cfg(test)]
mod tests;
