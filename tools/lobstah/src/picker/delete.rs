//! Ctrl-D: delete the task under the cursor in place (B8). It cannot be undone, so it asks first.
//!
//! The same daemon call as `lobstah delete`: a preview, then `confirm` and never `force`. A task with
//! Claude working in it is refused, as the command asks a second question for it. Only a single `y` or `Y`
//! confirms. Enter, Esc, Ctrl-C, any other key, a stop signal, the end of input and a read error call nothing.

use serde_json::{Value, json};

use super::keys::Key;
use super::markdown::strip_controls;
use super::rename::one_line;
use super::render::{CLEAR_ALL, HOME};
use super::run::{Deps, Failure, read_keys};
use super::state::{Item, State};
use super::text::{BOLD, DIM, age, styled};
use super::tty::Tty;

/// The facts the daemon reports, as one line (B8 rule 8).
pub(super) fn summary(report: &Value, now: i64) -> String {
    let turns = report["turns"].as_u64().unwrap_or(0);
    let path = report["task_path"].as_str().unwrap_or_default();
    let folder = if path.is_empty() {
        "no folder was ever created".to_owned()
    } else if report["folder_exists"].as_bool() == Some(true) {
        "its folder is kept".to_owned()
    } else {
        "its folder does not exist".to_owned()
    };
    let since = report["created_at"].as_str().and_then(crate::timefmt::epoch_secs);
    // no-mut: the parts are added below
    let mut parts = vec![format!("{turns} turn(s) of history"), folder];
    if let Some(then) = since {
        parts.push(format!("started {} ago", age(then, now)));
    }
    if report["live"].as_bool() == Some(true) {
        parts.push("a live Claude session ends with the delete".to_owned());
    }
    parts.join(" · ")
}

fn screen<T: Tty>(tty: &mut T, lines: &[String]) -> Result<(), Failure> {
    let body = lines.join("\r\n");
    Ok(tty.write(format!("{CLEAR_ALL}{HOME}{body}\r\n").as_bytes())?)
}

/// Shows a message and waits for any key.
fn notice<T: Tty>(tty: &mut T, text: String, color: bool) -> Result<(), Failure> {
    screen(tty, &[text, String::new(), styled("press any key to go back", &[DIM], color)])?;
    // Interrupted reads give no keys; wait for a real one.
    while let Some(keys) = read_keys(tty, None)? {
        if !keys.is_empty() {
            break;
        }
    }
    Ok(())
}

/// True only for one `y` or `Y` key and nothing else in the same read.
fn confirmed<T: Tty>(tty: &mut T) -> Result<bool, Failure> {
    loop {
        let Some(keys) = read_keys(tty, None)? else { return Ok(false) };
        match keys.as_slice() {
            [] => {}
            [Key::Text(t)] => return Ok(t == "y" || t == "Y"),
            _ => return Ok(false),
        }
    }
}

fn ask<T: Tty>(tty: &mut T, item: &Item, report: &Value, deps: &Deps<'_>) -> Result<(), Failure> {
    let head = format!("Delete {}  {}", item.short_id, strip_controls(&item.title));
    screen(
        tty,
        &[
            styled(&head, &[BOLD], deps.color),
            "─".repeat(usize::from(tty.size().0).min(80)),
            String::new(),
            summary(report, (deps.now)()),
            styled("This cannot be undone.", &[BOLD], deps.color),
            String::new(),
            styled("y: delete · any other key: cancel", &[DIM], deps.color),
        ],
    )
}

/// Ctrl-D on a row: at most the task `state.tasks[row]` is deleted.
pub(super) fn delete_row<T: Tty>(state: State, row: usize, tty: &mut T, deps: &Deps<'_>) -> Result<State, Failure> {
    let Some(item) = state.tasks.get(row).cloned() else { return Ok(state) };
    let report = match (deps.rpc)("task.delete", &json!({"selector": item.id})) {
        Ok(v) => v,
        Err(e) => {
            notice(tty, format!("Could not check {}: {}", item.short_id, one_line(&e)), deps.color)?;
            tty.write(CLEAR_ALL.as_bytes())?;
            return Ok(state);
        }
    };
    if report["working"].as_bool() == Some(true) {
        let text = format!(
            "Claude is working in {}. Stop it first, or run `lobstah delete {}`.",
            item.short_id, item.short_id
        );
        notice(tty, text, deps.color)?;
        tty.write(CLEAR_ALL.as_bytes())?;
        return Ok(state);
    }
    ask(tty, &item, &report, deps)?;
    // A key typed before the question was drawn must not answer it.
    tty.discard_input();
    if !confirmed(tty)? {
        tty.write(CLEAR_ALL.as_bytes())?;
        return Ok(state);
    }
    let gone = (deps.rpc)("task.delete", &json!({"selector": item.id, "confirm": true}));
    tty.write(CLEAR_ALL.as_bytes())?;
    match gone {
        Ok(_) => Ok(state.without_task(row)),
        Err(e) => {
            notice(tty, format!("Could not delete {}: {}", item.short_id, one_line(&e)), deps.color)?;
            tty.write(CLEAR_ALL.as_bytes())?;
            Ok(state)
        }
    }
}

#[cfg(test)]
mod tests;
