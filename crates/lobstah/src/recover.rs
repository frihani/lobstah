//! The `recover` command: show the evidence, then recover or leave the task paused.

use std::error::Error;
use std::io::{Read, Write};

use serde_json::{Value, json};

use crate::output;
use crate::run_cmd::Usage;

type Failure = Box<dyn Error>;

/// What the command did. `Attach` carries the daemon's reply for a task that now has a session.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Finished,
    Attach(Value),
}

/// Whether stdin and stdout are both terminals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    Yes,
    No,
}

/// Whether `--yes` was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Consent {
    Given,
    Missing,
}

/// What the command was asked about. `Any` carries how many tasks are interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Named,
    Any(usize),
}

/// What the command does, from the flags and the terminal alone.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Print the interrupted tasks and stop.
    List,
    /// Print what would be recovered and refuse.
    Preview,
    /// Several tasks and no name: print them and refuse.
    Refuse,
    /// Recover without a question.
    Recover,
    /// Ask on the terminal.
    Ask,
}

/// The decision table. Without a terminal and without `--yes` nothing is asked and nothing is read.
fn plan(target: Target, consent: Consent, terminal: Terminal) -> Step {
    match (target, consent, terminal) {
        (Target::Any(n), Consent::Given, _) if n > 1 => Step::Refuse,
        (_, Consent::Given, _) => Step::Recover,
        (_, Consent::Missing, Terminal::Yes) => Step::Ask,
        (Target::Named, Consent::Missing, Terminal::No) => Step::Preview,
        (Target::Any(_), Consent::Missing, Terminal::No) => Step::List,
    }
}

const NO_TERMINAL: &str = "no terminal to ask on. Pass --yes to recover this task, or run it in a terminal";
const SEVERAL: &str = "several tasks need recovery. Name one task and pass --yes";

/// The user's answer to the prompt.
#[derive(Debug, PartialEq, Eq)]
enum Choice {
    Recover,
    Leave,
    /// No input at all, as when stdin is closed.
    NoDecision,
}

/// Enter recovers. Any other text leaves the task paused. No line is no decision.
fn decide(line: Option<&str>) -> Choice {
    match line.map(str::trim) {
        None => Choice::NoDecision,
        Some("") => Choice::Recover,
        Some(_) => Choice::Leave,
    }
}

/// Reads one line, one byte at a time, so a later read sees the rest. `None` at the end of input.
pub(crate) fn read_line(stdin: &mut impl Read) -> Option<String> {
    let mut byte = [0u8; 1]; // no-mut: the reader fills the buffer
    let mut line = Vec::new(); // no-mut: the line grows byte by byte
    let mut ended = true; // no-mut: set when a newline stops the read
    while matches!(stdin.read(&mut byte), Ok(1)) {
        let [b] = byte;
        if b == b'\n' {
            ended = false;
            break;
        }
        line.push(b);
    }
    if ended && line.is_empty() { None } else { Some(String::from_utf8_lossy(&line).trim_end_matches('\r').to_owned()) }
}

/// The text printed before the prompt.
fn report_text(report: &Value) -> String {
    let text = |k: &str| report[k].as_str().unwrap_or_default();
    let age = match text("interrupted_at") {
        "" => String::new(),
        ago => format!("Interrupted {ago} ago.\n"),
    };
    format!("\n{}\n\nClaude was working when the runtime disappeared.\n{age}", text("title"))
}

fn list(tasks: &[Value], out: &mut impl Write) -> Result<(), Failure> {
    let head = if tasks.len() == 1 {
        "1 task needs recovery:".to_owned()
    } else {
        format!("{} tasks need recovery:", tasks.len())
    };
    output::line(out, &head)?;
    for (i, t) in tasks.iter().enumerate() {
        output::line(out, &format!("  {}  {}", i + 1, t["title"].as_str().unwrap_or_default()))?;
    }
    Ok(())
}

/// Picks one id from the interrupted tasks. One task is picked without a question.
fn pick(tasks: &[Value], stdin: &mut impl Read, out: &mut impl Write) -> Result<Option<String>, Failure> {
    let id_of = |t: &Value| t["id"].as_str().unwrap_or_default().to_owned();
    if let [only] = tasks {
        return Ok(Some(id_of(only)));
    }
    list(tasks, out)?;
    output::text(out, "\nNumber to choose, Enter for 1, anything else to cancel:\n> ")?;
    let answer = read_line(stdin);
    let index = match answer.as_deref().map(str::trim) {
        None | Some("") => Some(0),
        Some(n) => n.parse::<usize>().ok().and_then(|n| n.checked_sub(1)),
    };
    Ok(index.and_then(|i| tasks.get(i)).map(id_of))
}

/// Runs the command. `rpc` sends one request to the daemon.
///
/// Without a terminal and without `yes` it never reads `stdin`.
///
/// # Errors
///
/// Fails when the daemon call fails, the reply has no report, or the output cannot be written.
pub fn run<C>(
    rpc: C,
    stdin: &mut impl Read,
    out: &mut impl Write,
    selector: &str,
    yes: bool,
    terminal: Terminal,
) -> Result<Outcome, Failure>
where
    C: Fn(&str, &Value) -> Result<Value, Failure>,
{
    let consent = if yes { Consent::Given } else { Consent::Missing };
    if !selector.is_empty() {
        return match plan(Target::Named, consent, terminal) {
            Step::Preview => {
                let reply = rpc("task.recover", &json!({"selector": selector}))?;
                output::text(out, &report_text(report_of(&reply)?))?;
                Err(Usage::new(NO_TERMINAL).into())
            }
            step => one(&rpc, stdin, out, selector, step == Step::Recover),
        };
    }
    let all = rpc("task.recover", &json!({}))?;
    let tasks = all["summary"]["interrupted"].as_array().map_or(&[][..], Vec::as_slice);
    if tasks.is_empty() {
        output::line(out, "Nothing needs recovery.")?;
        return Ok(Outcome::Finished);
    }
    let step = plan(Target::Any(tasks.len()), consent, terminal);
    match step {
        Step::List => return list(tasks, out).map(|()| Outcome::Finished),
        Step::Refuse => {
            list(tasks, out)?;
            return Err(Usage::new(SEVERAL).into());
        }
        _ => {}
    }
    match pick(tasks, stdin, out)? {
        Some(id) => one(&rpc, stdin, out, &id, step == Step::Recover),
        None => {
            output::line(out, "Left as they are.")?;
            Ok(Outcome::Finished)
        }
    }
}

fn report_of(reply: &Value) -> Result<&Value, Failure> {
    Ok(reply.get("report").filter(|r| r.is_object()).ok_or("the daemon returned no recovery report")?)
}

fn one<C>(rpc: &C, stdin: &mut impl Read, out: &mut impl Write, selector: &str, yes: bool) -> Result<Outcome, Failure>
where
    C: Fn(&str, &Value) -> Result<Value, Failure>,
{
    let reply = rpc("task.recover", &json!({"selector": selector}))?;
    let report = report_of(&reply)?;
    output::text(out, &report_text(report))?;
    let task_id = report["task_id"].as_str().unwrap_or(selector);
    let choice = if yes {
        Choice::Recover
    } else {
        output::text(out, "\n[Enter] Recover and continue\n[any other text] Leave paused\n\n> ")?;
        decide(read_line(stdin).as_deref())
    };
    if choice == Choice::Recover {
        let started = rpc("task.recover", &json!({"selector": task_id, "action": "recover"}))?;
        if let Some(notice) = started["notice"].as_str() {
            output::line(out, notice)?;
        }
        return Ok(Outcome::Attach(started));
    }
    if choice == Choice::Leave {
        let _ = rpc("task.recover", &json!({"selector": task_id, "action": "leave"}));
    }
    output::line(out, "\nLeft paused.")?;
    Ok(Outcome::Finished)
}

#[cfg(test)]
mod tests;
