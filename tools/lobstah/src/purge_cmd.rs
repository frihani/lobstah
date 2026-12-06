//! `lobstah purge`: list the empty initiated tasks, ask, then delete them (SPEC section 31.2, first half).
//!
//! Two daemon calls, never one. The confirmed call sends the exact full ids it listed. Only this command calls
//! `task.purge`. Old Telegram topics are not handled. Task folders are kept: the daemon removes rows and sessions.

use std::error::Error;
use std::io::{Read, Write};

use clap::Args;
use serde_json::{Value, json};

use crate::delete_cmd::{Failure, age};
use crate::output;
use crate::recover::{Terminal, read_line};
use crate::run_cmd::Usage;

/// The arguments of `purge`.
#[derive(Args, Debug)]
pub struct PurgeArgs {
    /// Print the candidates and the result as JSON
    #[arg(long)]
    json: bool,
    /// Purge without asking. Needed when stdin or stdout is not a terminal
    #[arg(long)]
    yes: bool,
}

/// What the command does after the list, from `--yes` and the terminal alone.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Refuse: nobody can answer.
    Preview,
    Ask,
    Purge,
}

fn plan(yes: bool, terminal: Terminal) -> Step {
    match (yes, terminal) {
        (true, _) => Step::Purge,
        (false, Terminal::Yes) => Step::Ask,
        (false, Terminal::No) => Step::Preview,
    }
}

const NO_TERMINAL: &str = "no terminal to ask on. Pass --yes to purge these tasks, or run it in a terminal";
const NONE: &str = "No empty initiated tasks to purge.";

fn list_text(found: &[Value], now: &str) -> String {
    // no-mut: lines are added below
    let mut lines = vec![format!("{} initiated session(s) with no output, eligible for deletion:", found.len())];
    for t in found {
        let when = age(t["created_at"].as_str().unwrap_or_default(), now);
        lines.push(format!("  {}, started {when}", t["title"].as_str().unwrap_or_default()));
    }
    lines.push("Sessions with no output are deleted locally, like `lobstah delete`.".to_owned());
    lines.push("The task folders are kept. Only database rows and sessions are removed.".to_owned());
    lines.push("Old Telegram topics are not handled in this version.".to_owned());
    lines.push("This cannot be undone.".to_owned());
    lines.join("\n")
}

fn count(done: &Value, key: &str) -> usize {
    done[key].as_array().map_or(0, Vec::len)
}

fn result_text(done: &Value) -> String {
    // no-mut: lines are added below
    let mut lines = vec![format!(
        "Purged: {} deleted, {} skipped, {} failed.",
        count(done, "deleted"),
        count(done, "skipped"),
        count(done, "failed")
    )];
    for t in done["failed"].as_array().into_iter().flatten() {
        lines.push(format!("  failed, kept: {}", t["title"].as_str().unwrap_or_default()));
    }
    lines.join("\n")
}

/// Runs `lobstah purge`. `rpc` sends one request to the daemon. `now` is the current RFC 3339 time.
///
/// Without a terminal and without `--yes` it never reads `stdin`. With no candidates it asks nothing.
///
/// # Errors
///
/// Fails with [`Usage`] when nobody can confirm, with the daemon or output error, and when a delete failed.
pub fn run<C>(
    rpc: C,
    stdin: &mut impl Read,
    out: &mut impl Write,
    args: &PurgeArgs,
    terminal: Terminal,
    now: &str,
) -> Result<(), Failure>
where
    C: Fn(&str, &Value) -> Result<Value, Failure>,
{
    let first = rpc("task.purge", &json!({"confirm": false, "ids": []}))?;
    let found = first["candidates"].as_array().cloned().unwrap_or_default();
    if found.is_empty() {
        let shown = if args.json { first.to_string() } else { NONE.to_owned() };
        return Ok(output::line(out, &shown)?);
    }
    let shown = if args.json { first.to_string() } else { list_text(&found, now) };
    output::line(out, &shown)?;
    let step = plan(args.yes, terminal);
    if step == Step::Preview {
        return Err(Usage::new(NO_TERMINAL).into());
    }
    if step == Step::Ask {
        output::text(out, "Purge everything above? [y/N]: ")?;
        if !matches!(read_line(stdin).as_deref().map(str::trim), Some("y" | "Y")) {
            return Ok(output::line(out, "Not purged.")?);
        }
    }
    let ids: Vec<&str> = found.iter().filter_map(|t| t["id"].as_str()).collect();
    let done = rpc("task.purge", &json!({"confirm": true, "ids": ids}))?;
    output::line(out, &if args.json { done.to_string() } else { result_text(&done) })?;
    match count(&done, "failed") {
        0 => Ok(()),
        n => Err(Box::<dyn Error>::from(format!("{n} task(s) could not be deleted and were kept"))),
    }
}

#[cfg(test)]
mod tests;
