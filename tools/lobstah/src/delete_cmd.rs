//! `lobstah delete`: report what a delete removes, ask, then delete (SPEC section 31.1).
//!
//! Two daemon calls, never one. The task folder is kept: the daemon removes database rows and ends the session.

use std::error::Error;
use std::io::{IsTerminal, Read, Write};

use clap::Args;
use serde_json::{Value, json};

use crate::output;
use crate::picker::entry::pick_on_terminal;
use crate::picker::select::{Pick, pick_id};
use crate::recover::{Terminal, read_line};
use crate::run_cmd::Usage;
use crate::timefmt;

pub(crate) type Failure = Box<dyn Error>;

/// The arguments of `delete`.
#[derive(Args, Debug)]
pub struct DeleteArgs {
    /// Print the report and the result as JSON
    #[arg(long)]
    json: bool,
    /// Delete without asking. Needs a task. Needed when stdin or stdout is not a terminal
    #[arg(long)]
    yes: bool,
    /// Task id, short id, slug or part of the title
    #[arg(num_args = 0..)]
    task: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Consent {
    Given,
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Named {
    Yes,
    No,
}

/// What the command does, from the arguments and the terminal alone.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    NeedTask,
    YesNeedsTask,
    /// Print the report and refuse.
    Preview,
    Ask,
    Delete,
}

fn plan(named: Named, consent: Consent, terminal: Terminal) -> Step {
    match (named, consent, terminal) {
        (Named::No, Consent::Given, _) => Step::YesNeedsTask,
        (Named::No, Consent::Missing, _) => Step::NeedTask,
        (Named::Yes, Consent::Given, _) => Step::Delete,
        (Named::Yes, Consent::Missing, Terminal::Yes) => Step::Ask,
        (Named::Yes, Consent::Missing, Terminal::No) => Step::Preview,
    }
}

const NEED_TASK: &str = "name the task to delete. A pick is offered only on a terminal, without --yes and --json";
const YES_NEEDS_TASK: &str = "--yes needs a task. Name the task to delete";
const NO_TERMINAL: &str = "no terminal to ask on. Pass --yes to delete this task, or run it in a terminal";

/// The terminal state of this process.
pub fn terminal() -> Terminal {
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() { Terminal::Yes } else { Terminal::No }
}

/// `4m`, `3h` or `2d`. A time that cannot be read is shown as it is.
pub(crate) fn age(created: &str, now: &str) -> String {
    let (Some(then), Some(at)) = (timefmt::epoch_secs(created), timefmt::epoch_secs(now)) else {
        return format!("at {created}");
    };
    let secs = (at - then).max(0);
    let text = match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    };
    format!("{text} ago")
}

/// What the daemon saw of the task folder. The report and the result read the same facts.
#[derive(Debug, PartialEq, Eq)]
enum Folder<'a> {
    NeverCreated,
    Kept(&'a str),
    Missing(&'a str),
}

fn folder_of(facts: &Value) -> Folder<'_> {
    let path = facts["task_path"].as_str().unwrap_or_default();
    match (path.is_empty(), facts["folder_exists"].as_bool() == Some(true)) {
        (true, _) => Folder::NeverCreated,
        (false, true) => Folder::Kept(path),
        (false, false) => Folder::Missing(path),
    }
}

/// The facts of the confirmed call when the daemon sent them, else the facts of the report.
fn seen<'a>(report: &'a Value, done: &'a Value) -> &'a Value {
    if done.get("task_path").is_some() { done } else { report }
}

fn report_text(r: &Value, now: &str) -> String {
    let text = |k: &str| r[k].as_str().unwrap_or_default();
    let flag = |k: &str| r[k].as_bool() == Some(true);
    let folder = match folder_of(r) {
        Folder::NeverCreated => "no folder was ever created".to_owned(),
        Folder::Kept(path) => format!("folder {path}"),
        Folder::Missing(path) => format!("folder {path} does not exist"),
    };
    // no-mut: lines are added below
    let mut lines = vec![
        format!("Delete \"{}\"?", text("title")),
        format!(
            "  {} turn(s) of history, {folder}, started {}",
            r["turns"].as_u64().unwrap_or(0),
            age(text("created_at"), now)
        ),
    ];
    if flag("live") {
        lines.push("  A live Claude session exists and ends with the delete.".to_owned());
    }
    if flag("working") {
        lines.push("  Claude is working in this task now.".to_owned());
    }
    if flag("folder_exists") {
        lines.push("  The folder is kept. Only database rows are removed.".to_owned());
    }
    lines.push("  This cannot be undone.".to_owned());
    lines.join("\n")
}

fn result_text(report: &Value, done: &Value) -> String {
    let head = format!("Deleted \"{}\".", done["title"].as_str().unwrap_or_default());
    let folder = match folder_of(seen(report, done)) {
        Folder::NeverCreated => "No folder was ever created.".to_owned(),
        Folder::Kept(path) => format!("The folder was kept: {path}"),
        Folder::Missing(path) => format!("The folder {path} does not exist."),
    };
    format!("{head}\n{folder}")
}

/// The selector words, else the task the user picks. The pick only names the task: every later step stays.
/// It runs only on a terminal and without `--yes` and `--json`. `None` is a cancel.
pub fn chosen<C>(
    rpc: &C,
    args: &DeleteArgs,
    terminal: Terminal,
    stdin: &mut impl Read,
    out: &mut impl Write,
) -> Result<Option<String>, Failure>
where
    C: Fn(&str, &Value) -> Result<Value, Failure>,
{
    let words = args.task.join(" ");
    if !words.trim().is_empty() || args.yes || args.json || terminal == Terminal::No {
        return Ok(Some(words));
    }
    pick_id(Pick::Delete, rpc, stdin, out, "")
}

/// Like [`run`], and on a terminal with no task, `--yes` or `--json` the pick is the full picker. The pick only
/// names the task: the picker is restored first, and every later step and question is the same as for a named task.
///
/// # Errors
///
/// As [`run`].
pub fn run_picking<C>(
    rpc: C,
    stdin: &mut impl Read,
    out: &mut impl Write,
    args: &DeleteArgs,
    terminal: Terminal,
    now: &str,
) -> Result<(), Failure>
where
    C: Fn(&str, &Value) -> Result<Value, Failure>,
{
    let asks = args.task.join(" ").trim().is_empty() && !args.yes && !args.json && terminal == Terminal::Yes;
    if !asks {
        return run(rpc, stdin, out, args, terminal, now);
    }
    let Some(task) = pick_on_terminal(Pick::Delete, &rpc, (&mut *stdin, &mut *out))? else { return Ok(()) };
    let named = DeleteArgs { json: args.json, yes: args.yes, task: vec![task["id"].as_str().unwrap_or("").to_owned()] };
    run(rpc, stdin, out, &named, terminal, now)
}

/// Runs `lobstah delete`. `rpc` sends one request to the daemon. `now` is the current RFC 3339 time.
///
/// Without a terminal and without `--yes` it never reads `stdin`. The confirmed call names the task by its full id.
///
/// # Errors
///
/// Fails with [`Usage`] for a wrong use, and with the daemon or output error otherwise.
pub fn run<C>(
    rpc: C,
    stdin: &mut impl Read,
    out: &mut impl Write,
    args: &DeleteArgs,
    terminal: Terminal,
    now: &str,
) -> Result<(), Failure>
where
    C: Fn(&str, &Value) -> Result<Value, Failure>,
{
    let Some(selector) = chosen(&rpc, args, terminal, stdin, out)? else { return Ok(()) };
    let named = if selector.trim().is_empty() { Named::No } else { Named::Yes };
    let consent = if args.yes { Consent::Given } else { Consent::Missing };
    let step = plan(named, consent, terminal);
    match step {
        Step::NeedTask => return Err(Usage::new(NEED_TASK).into()),
        Step::YesNeedsTask => return Err(Usage::new(YES_NEEDS_TASK).into()),
        _ => {}
    }
    let report = rpc("task.delete", &json!({"selector": selector.trim()}))?;
    let id = report["task_id"].as_str().ok_or("the daemon returned no task id")?;
    if step != Step::Delete {
        let shown = if args.json { report.to_string() } else { report_text(&report, now) };
        output::line(out, &shown)?;
    }
    if step == Step::Preview {
        return Err(Usage::new(NO_TERMINAL).into());
    }
    if step == Step::Ask {
        output::text(out, "Delete it? [y/N]: ")?;
        if !matches!(read_line(stdin).as_deref().map(str::trim), Some("y" | "Y")) {
            return Ok(output::line(out, "Not deleted.")?);
        }
    }
    // The user confirmed after the report, which names a working turn, so `force` is set.
    let done = rpc("task.delete", &json!({"selector": id, "confirm": true, "force": true}))?;
    let shown = if args.json {
        let facts = seen(&report, &done);
        let kept = facts["folder_exists"].as_bool() == Some(true);
        json!({"task_id": id, "title": done["title"], "deleted": true, "task_path": facts["task_path"], "folder_kept": kept})
            .to_string()
    } else {
        result_text(&report, &done)
    };
    Ok(output::line(out, &shown)?)
}

#[cfg(test)]
mod tests;
