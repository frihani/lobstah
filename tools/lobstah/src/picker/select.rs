//! The numbered line selector (SPEC B1) and the pick by activity. Input and output are arguments,
//! and the daemon call is a closure, so no test needs a terminal or a daemon.
//! A cancel is `None`: the caller prints nothing and exits 0 (decision 10).

use std::error::Error;
use std::io::{Read, Write};

use serde_json::{Value, json};

use crate::picker::filter::{Scope, in_scope};
use crate::picker::text::{age, runtime_label, truncate};
use crate::recover::read_line;
use crate::{output, timefmt};

type Failure = Box<dyn Error>;

const NONE_OPEN: &str = "there are no open tasks";
const NONE_OPEN_START: &str = "there are no open tasks. Run `lobstah` in a project directory to start one";
const NONE_FINISHED: &str = "there are no finished tasks";
const LABEL_RUNES: usize = 44;

/// One row: a label and its columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub columns: Vec<String>,
}

/// The widest cell of each column, in runes.
fn widths(items: &[Item]) -> Vec<usize> {
    // no-mut: grown while the rows are read
    let mut w: Vec<usize> = Vec::new();
    for item in items {
        for (i, c) in item.columns.iter().enumerate() {
            let n = c.chars().count();
            match w.get_mut(i) {
                Some(slot) => *slot = (*slot).max(n),
                None => w.push(n),
            }
        }
    }
    w
}

fn row(item: &Item, widths: &[usize]) -> String {
    let cells: Vec<String> = item
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| format!("  {c:<w$}", w = widths.get(i).copied().unwrap_or(0)))
        .collect();
    format!("{}{}", item.label, cells.concat()).trim_end().to_owned()
}

/// Prints the prompt and the rows, reads one line and returns the chosen index. `None` is a cancel (end of input).
/// No row is an error. One row is returned with no output. An empty line chooses `preselect`.
///
/// # Errors
///
/// Fails with no rows, and with a line that is not a number from 1 to the row count.
pub fn select_line(
    input: &mut impl Read,
    out: &mut impl Write,
    prompt: &str,
    items: &[Item],
    preselect: usize,
) -> Result<Option<usize>, Failure> {
    match items.len() {
        0 => return Err("nothing to choose from".into()),
        1 => return Ok(Some(0)),
        _ => {}
    }
    let preselect = if preselect < items.len() { preselect } else { 0 };
    let w = widths(items);
    output::line(out, prompt)?;
    for (i, item) in items.iter().enumerate() {
        output::line(out, &format!("  {:>2}) {}", i + 1, row(item, &w)))?;
    }
    output::text(out, &format!("Choose 1-{} [{}]: ", items.len(), preselect + 1))?;
    out.flush()?;
    let Some(line) = read_line(input) else { return Ok(None) };
    let line = line.trim();
    if line.is_empty() {
        return Ok(Some(preselect));
    }
    match line.parse::<usize>() {
        Ok(n) if (1..=items.len()).contains(&n) => Ok(Some(n - 1)),
        _ => Err(format!("{line:?} is not a choice between 1 and {}", items.len()).into()),
    }
}

/// Which command asks for a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Attach,
    Done,
    Archive,
    Reopen,
    Stop,
    Esc,
    Delete,
}

impl Pick {
    #[must_use]
    pub fn prompt(self) -> &'static str {
        match self {
            Pick::Attach => "Attach to which task?",
            Pick::Done => "Mark which task done?",
            Pick::Archive => "Archive which task?",
            Pick::Reopen => "Reopen which task?",
            Pick::Stop => "Stop Claude for which task?",
            Pick::Esc => "Interrupt Claude for which task?",
            Pick::Delete => "Delete which task?",
        }
    }

    #[must_use]
    pub fn empty(self) -> &'static str {
        match self {
            Pick::Done => NONE_OPEN,
            Pick::Archive | Pick::Reopen => NONE_FINISHED,
            Pick::Attach | Pick::Stop | Pick::Esc | Pick::Delete => NONE_OPEN_START,
        }
    }

    fn offers(self, lifecycle: &str) -> bool {
        match self {
            Pick::Done | Pick::Stop | Pick::Esc => in_scope(lifecycle, Scope::Open),
            Pick::Archive | Pick::Reopen => !in_scope(lifecycle, Scope::Open),
            Pick::Attach | Pick::Delete => in_scope(lifecycle, Scope::ByActivityWithDone),
        }
    }
}

fn field<'a>(t: &'a Value, key: &str) -> &'a str {
    t[key].as_str().unwrap_or("")
}

fn item(kind: Pick, t: &Value, now: i64) -> Item {
    let since = timefmt::epoch_secs(field(t, "updated_at")).unwrap_or(now);
    let when = age(since, now);
    let columns = match kind {
        Pick::Done => vec![field(t, "turn").to_owned(), when],
        Pick::Archive | Pick::Reopen => vec![field(t, "lifecycle").to_lowercase(), when],
        Pick::Attach | Pick::Stop | Pick::Esc | Pick::Delete => {
            let alive = t["tmux_alive"].as_bool() == Some(true);
            vec![field(t, "turn").to_owned(), runtime_label(field(t, "runtime"), alive, 0), when]
        }
    };
    Item { label: truncate(field(t, "title"), LABEL_RUNES), columns }
}

/// The seconds since the epoch now.
#[must_use]
pub fn now_secs() -> i64 {
    timefmt::epoch_secs(&timefmt::now_rfc3339()).unwrap_or(0)
}

/// Asks the daemon for the tasks `kind` offers, lets the user choose one and returns it. `None` is a cancel.
/// `done` lists by activity, newest first, and starts on `current_id` when it is in the list.
///
/// # Errors
///
/// Fails with the exact empty text of the command when no task is offered, and with the daemon or input error.
pub fn pick_task(
    kind: Pick,
    rpc: impl Fn(&str, &Value) -> Result<Value, Failure>,
    input: &mut impl Read,
    out: &mut impl Write,
    now: i64,
    current_id: &str,
) -> Result<Option<Value>, Failure> {
    let all = kind != Pick::Done;
    let listed = rpc("task.list", &json!({ "all": all }))?;
    // no-mut: the list is sorted below
    let mut tasks: Vec<Value> = listed["tasks"]
        .as_array()
        .map(|a| a.iter().filter(|t| kind.offers(&field(t, "lifecycle").to_lowercase())).cloned().collect())
        .unwrap_or_default();
    if tasks.is_empty() {
        return Err(kind.empty().into());
    }
    if kind == Pick::Done {
        tasks.sort_by(|a, b| field(b, "updated_at").cmp(field(a, "updated_at")));
    }
    let items: Vec<Item> = tasks.iter().map(|t| item(kind, t, now)).collect();
    let preselect = match kind {
        Pick::Done if !current_id.is_empty() => tasks.iter().rposition(|t| field(t, "id") == current_id).unwrap_or(0),
        _ => 0,
    };
    let picked = select_line(input, out, kind.prompt(), &items, preselect)?;
    Ok(picked.and_then(|i| tasks.get(i).cloned()))
}

/// Like [`pick_task`], and returns the task id.
///
/// # Errors
///
/// As [`pick_task`].
pub fn pick_id(
    kind: Pick,
    rpc: impl Fn(&str, &Value) -> Result<Value, Failure>,
    input: &mut impl Read,
    out: &mut impl Write,
    current_id: &str,
) -> Result<Option<String>, Failure> {
    let task = pick_task(kind, rpc, input, out, now_secs(), current_id)?;
    Ok(task.map(|t| field(&t, "id").to_owned()))
}

#[cfg(test)]
mod tests;
