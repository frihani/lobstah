//! The `recover` command: show the evidence, then recover or leave the task paused.

use std::error::Error;
use std::io::{Read, Write};

use serde_json::{Value, json};

use crate::output;

type Failure = Box<dyn Error>;

/// What the command did. `Attach` carries the daemon's reply for a task that now has a session.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Finished,
    Attach(Value),
}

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
fn read_line(stdin: &mut impl Read) -> Option<String> {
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

/// Picks one id from the interrupted tasks. One task is picked without a question.
fn pick(tasks: &[Value], stdin: &mut impl Read, out: &mut impl Write) -> Result<Option<String>, Failure> {
    let id_of = |t: &Value| t["id"].as_str().unwrap_or_default().to_owned();
    if let [only] = tasks {
        return Ok(Some(id_of(only)));
    }
    output::line(out, &format!("{} tasks need recovery:", tasks.len()))?;
    for (i, t) in tasks.iter().enumerate() {
        output::line(out, &format!("  {}  {}", i + 1, t["title"].as_str().unwrap_or_default()))?;
    }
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
/// # Errors
///
/// Fails when the daemon call fails, the reply has no report, or the output cannot be written.
pub fn run<C>(
    rpc: C,
    stdin: &mut impl Read,
    out: &mut impl Write,
    selector: &str,
    yes: bool,
) -> Result<Outcome, Failure>
where
    C: Fn(&str, &Value) -> Result<Value, Failure>,
{
    if !selector.is_empty() {
        return one(&rpc, stdin, out, selector, yes);
    }
    let all = rpc("task.recover", &json!({}))?;
    let tasks = all["summary"]["interrupted"].as_array().map_or(&[][..], Vec::as_slice);
    if tasks.is_empty() {
        output::line(out, "Nothing needs recovery.")?;
        return Ok(Outcome::Finished);
    }
    match pick(tasks, stdin, out)? {
        Some(id) => one(&rpc, stdin, out, &id, yes),
        None => {
            output::line(out, "Left as they are.")?;
            Ok(Outcome::Finished)
        }
    }
}

fn one<C>(rpc: &C, stdin: &mut impl Read, out: &mut impl Write, selector: &str, yes: bool) -> Result<Outcome, Failure>
where
    C: Fn(&str, &Value) -> Result<Value, Failure>,
{
    let reply = rpc("task.recover", &json!({"selector": selector}))?;
    let report = reply.get("report").filter(|r| r.is_object()).ok_or("the daemon returned no recovery report")?;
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
