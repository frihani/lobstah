//! `lobstah remind`, `lobstah reminders` and `lobstah unremind` (SPEC 68.5 to 68.7). Part 1: no firing, no delivery.
//!
//! The time rules are UTC (see DESIGN.md). Every error exits 1, a usage error too. Stored text is cleaned
//! before it is printed, on the success path and on the error path.

use std::error::Error;
use std::io::Write;

use clap::Args;
use lobstah_claude::hooks::HookEnv;
use lobstah_core::{recur, search};
use serde_json::{Value, json};

use crate::current;
use crate::find_cmd::{Highlight, clean, safe_error};
use crate::output;
use crate::timefmt;

type Failure = Box<dyn Error>;

const REMIND_USAGE: &str = "usage: lobstah remind <task> [--at <time>] [--every <rule>] [--keep-open] \"<prompt>\"";
const REMIND_HELP: &str = "usage: lobstah remind <task> [--at <time>] [--every <rule>] [--keep-open] \"<prompt>\"\n\n\
Record a reminder for a task. The text is delivered into the task when it is due.\n\n\
  --at <time>     YYYY-MM-DDTHH:MM, YYYY-MM-DD HH:MM or YYYY-MM-DD (UTC). Optional with --every\n\
  --every <rule>  daily:HH:MM, weekly:DOW:HH:MM, monthly:DD:HH:MM or hourly:H1-H2\n\
  --keep-open     keep the session running after the reminder\n\
  -h, --help      print this text";
const LIST_HELP: &str = "usage: lobstah reminders [--all] [--json]\n\n\
  --all       also list fired reminders\n\
  --json      print the reminders as indented JSON\n\
  -h, --help  print this text";
const UNREMIND_USAGE: &str = "usage: lobstah unremind <id>";
const UNREMIND_HELP: &str = "usage: lobstah unremind <id>\n\n\
Cancel a pending reminder. <id> is the short id from `lobstah reminders` or the full id.";
const PROMPT_CELLS: usize = 70;

/// The words of `remind`. The command parses its own flags so its errors match the spec.
#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct RemindArgs {
    /// Task, flags and prompt words
    #[arg(num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
    words: Vec<String>,
}

/// The words of `reminders`.
#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct RemindersArgs {
    /// Flags
    #[arg(num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
    words: Vec<String>,
}

/// The words of `unremind`.
#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct UnremindArgs {
    /// Flags and the id
    #[arg(num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
    words: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Help,
    Create { selector: String, prompt: String, due_secs: i64, recur: String, keep_open: bool },
}

#[derive(Default)]
struct Draft {
    selector: Option<String>,
    words: Vec<String>,
    at: Option<String>,
    every: Option<String>,
    keep_open: bool,
}

/// Splits `--name=value` and returns the name with the inline value.
fn split_flag(arg: &str) -> (&str, Option<&str>) {
    match arg.split_once('=') {
        Some((name, value)) if name.starts_with("--") => (name, Some(value)),
        _ => (arg, None),
    }
}

fn scan(rest: &[String], acc: Draft) -> Result<Option<Draft>, Failure> {
    let Some((head, tail)) = rest.split_first() else { return Ok(Some(acc)) };
    let (name, inline) = split_flag(head);
    let valued = matches!(name, "--at" | "--every");
    let (value, after) = match (valued, inline, tail.split_first()) {
        (false, _, _) => (None, tail),
        (true, Some(v), _) => (Some(v.to_owned()), tail),
        (true, None, Some((v, after))) => (Some(v.clone()), after),
        (true, None, None) => return Err(format!("remind: {name} needs a value").into()),
    };
    match name {
        "--help" | "-h" => Ok(None),
        "--at" => scan(after, Draft { at: value, ..acc }),
        "--every" => scan(after, Draft { every: value, ..acc }),
        "--keep-open" => scan(after, Draft { keep_open: true, ..acc }),
        flag if flag.starts_with("--") => Err(format!("remind: unknown flag {head}").into()),
        _ if acc.selector.is_none() => scan(tail, Draft { selector: Some(head.clone()), ..acc }),
        _ => scan(tail, Draft { words: acc.words.into_iter().chain([head.clone()]).collect(), ..acc }),
    }
}

/// Builds the plan. `now` is seconds since the epoch. A rule error text is the spec's, unchanged.
fn plan_remind(words: &[String], now: i64) -> Result<Plan, Failure> {
    let Some(draft) = scan(words, Draft::default())? else { return Ok(Plan::Help) };
    let at = draft.at.as_deref().map(recur::parse_due).transpose()?;
    let rule = draft.every.as_deref().map(recur::parse).transpose()?;
    let due = at.or_else(|| rule.as_ref().map(|r| recur::next_after(r, now)));
    let prompt = draft.words.join(" ");
    match (draft.selector, due) {
        (Some(selector), Some(due_secs)) if !prompt.trim().is_empty() => Ok(Plan::Create {
            selector,
            prompt,
            due_secs,
            recur: draft.every.unwrap_or_default(),
            keep_open: draft.keep_open,
        }),
        _ => Err(REMIND_USAGE.into()),
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn safe(t: &str) -> String {
    clean(t, Highlight::Off)
}

/// `YYYY-MM-DD HH:MM` of a stored RFC 3339 time. The text as it is when it cannot be read.
fn minute_of(stamp: &str) -> String {
    search::epoch_secs(stamp).map_or_else(|| safe(stamp), recur::minute_text)
}

/// The lines printed after a create.
fn created_lines(view: &Value) -> Vec<String> {
    let short = safe(text(view, "short_id"));
    let recurs = (!text(view, "recur").is_empty()).then(|| format!("  recurs: {}", safe(text(view, "recur"))));
    [
        Some(format!("{short}  due {}", minute_of(text(view, "due_at")))),
        Some(format!("  {}", safe(text(view, "prompt")))),
    ]
    .into_iter()
    .chain([recurs, Some(format!("  cancel with: lobstah unremind {short}"))])
    .flatten()
    .collect()
}

/// Runs `lobstah remind`.
///
/// # Errors
///
/// Fails with a `remind:` message, the usage text, or the daemon error. Control characters are removed from all of them.
pub fn run_remind(args: &RemindArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    let now = search::epoch_secs(&timefmt::now_rfc3339()).unwrap_or(0);
    remind(&|m, p| current::call(env, m, p), &args.words, now, out)
}

fn remind(call: Call<'_>, words: &[String], now: i64, out: &mut impl Write) -> Result<(), Failure> {
    let plan = plan_remind(words, now).map_err(safe_error)?;
    let Plan::Create { selector, prompt, due_secs, recur, keep_open } = plan else {
        return Ok(output::line(out, REMIND_HELP)?);
    };
    let params = json!({
        "selector": selector, "prompt": prompt, "due_at": search::rfc3339(due_secs),
        "recur": recur, "keep_open": keep_open,
    });
    let view = call("reminder.create", &params).map_err(safe_error)?;
    created_lines(&view).iter().try_for_each(|l| output::line(out, l))?;
    Ok(())
}

type Call<'a> = &'a dyn Fn(&str, &Value) -> Result<Value, Failure>;

#[derive(Debug, PartialEq, Eq)]
enum ListPlan {
    Help,
    List { all: bool, json: bool },
}

fn plan_list(words: &[String]) -> Result<ListPlan, Failure> {
    words.iter().try_fold(ListPlan::List { all: false, json: false }, |acc, w| match (acc, w.as_str()) {
        (ListPlan::Help, _) | (_, "--help" | "-h") => Ok(ListPlan::Help),
        (ListPlan::List { json, .. }, "--all") => Ok(ListPlan::List { all: true, json }),
        (ListPlan::List { all, .. }, "--json") => Ok(ListPlan::List { all, json: true }),
        _ => Err(format!("reminders: unknown argument {w}").into()),
    })
}

/// The prompt on one line, cut to 70 characters with an ellipsis in the 70th place.
fn one_line(prompt: &str) -> String {
    let flat = safe(prompt).split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > PROMPT_CELLS {
        flat.chars().take(PROMPT_CELLS - 1).chain(['\u{2026}']).collect()
    } else {
        flat
    }
}

fn state_of(view: &Value) -> String {
    if view["cancelled"].as_bool() == Some(true) {
        "cancelled".to_owned()
    } else if text(view, "fired_at").is_empty() {
        "pending".to_owned()
    } else {
        format!("fired:{}", safe(text(view, "fired_via")))
    }
}

/// The table: columns padded to the widest cell plus two spaces, the last column not padded.
fn table_lines(views: &[Value]) -> Vec<String> {
    let dash = |t: &str| if t.is_empty() { "-".to_owned() } else { safe(t) };
    let header = ["ID", "STATE", "DUE", "RECUR", "TASK", "PROMPT"].map(str::to_owned);
    let body = views.iter().map(|v| {
        [
            safe(text(v, "short_id")),
            state_of(v),
            minute_of(text(v, "due_at")),
            dash(text(v, "recur")),
            safe(text(v, "task_short_id")),
            one_line(text(v, "prompt")),
        ]
    });
    let rows: Vec<[String; 6]> = std::iter::once(header).chain(body).collect();
    let width = |col: usize| rows.iter().map(|r| r[col].chars().count()).max().unwrap_or(0) + 2;
    let widths: Vec<usize> = (0..5).map(width).collect();
    rows.iter()
        .map(|r| {
            let cells = r.iter().enumerate().map(|(i, c)| match widths.get(i) {
                Some(w) => format!("{c:<w$}"),
                None => c.clone(),
            });
            cells.collect::<String>()
        })
        .collect()
}

/// Runs `lobstah reminders`.
///
/// # Errors
///
/// Fails with `reminders: unknown argument <arg>` or the daemon error. Control characters are removed.
pub fn run_list(args: &RemindersArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    list(&|m, p| current::call(env, m, p), &args.words, out)
}

fn list(call: Call<'_>, words: &[String], out: &mut impl Write) -> Result<(), Failure> {
    let ListPlan::List { all, json } = plan_list(words).map_err(safe_error)? else {
        return Ok(output::line(out, LIST_HELP)?);
    };
    let got = call("reminder.list", &json!({"all": all})).map_err(safe_error)?;
    let views = got["reminders"].as_array().map_or(&[][..], Vec::as_slice);
    if json {
        return Ok(output::line(out, &serde_json::to_string_pretty(views)?)?);
    }
    let lines = if views.is_empty() {
        vec![
            "no reminders recorded yet".to_owned(),
            "  record one with: lobstah remind <task> --at <time> \"<prompt>\"".to_owned(),
            "  or recurring:    lobstah remind <task> --every <rule> \"<prompt>\"".to_owned(),
        ]
    } else {
        table_lines(views)
    };
    Ok(lines.iter().try_for_each(|l| output::line(out, l))?)
}

#[derive(Debug, PartialEq, Eq)]
enum CancelPlan {
    Help,
    Cancel(String),
}

fn plan_unremind(words: &[String]) -> Result<CancelPlan, Failure> {
    let (id, help) = words.iter().try_fold((None::<&String>, false), |(id, help), w| match w.as_str() {
        "--help" | "-h" => Ok((id, true)),
        flag if flag.starts_with("--") => Err(format!("unremind: unknown flag {w}")),
        _ if id.is_some() => Err(format!("unremind: unexpected argument {w}")),
        _ => Ok((Some(w), help)),
    })?;
    match (help, id) {
        (true, _) => Ok(CancelPlan::Help),
        (false, Some(id)) => Ok(CancelPlan::Cancel(id.clone())),
        (false, None) => Err(UNREMIND_USAGE.into()),
    }
}

/// Runs `lobstah unremind`.
///
/// # Errors
///
/// Fails with an `unremind:` message, the usage text, or the daemon error. Control characters are removed.
pub fn run_unremind(args: &UnremindArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    unremind(&|m, p| current::call(env, m, p), &args.words, out)
}

fn unremind(call: Call<'_>, words: &[String], out: &mut impl Write) -> Result<(), Failure> {
    let CancelPlan::Cancel(id) = plan_unremind(words).map_err(safe_error)? else {
        return Ok(output::line(out, UNREMIND_HELP)?);
    };
    call("reminder.cancel", &json!({"id": id})).map_err(safe_error)?;
    Ok(output::line(out, &format!("cancelled {}; it will not fire", safe(&id)))?)
}

#[cfg(test)]
mod tests;
