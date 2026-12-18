//! `lobstah run` with no `--list`: types a chosen command into the task's Claude pane as `! command`.
//!
//! The command text, never its position, goes to the daemon. The daemon checks it again.

use std::error::Error;
use std::io::BufRead;
use std::io::Write;

use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;

use crate::current;
use crate::output;
use crate::run_cmd::Usage;

type Failure = Box<dyn Error>;

/// Most commands the offer holds. The daemon's own maximum.
const OFFER_MAX: usize = 10;

/// The usage error for the wrong number of words after `--`.
const ONE_ARGUMENT: &str =
    "give the command as ONE argument after --. Quote the whole command, for example: lobstah run -- 'rm \"my file\"'";

/// The same error with no terminal and no `--yes`: both rules are broken.
const MANY_NO_TERMINAL: &str = "no terminal to confirm on. Add --yes to send without a prompt, and give the command as ONE quoted argument after --, for example: lobstah run --yes -- 'rm \"my file\"'";

/// The usage error for a choice with no terminal.
const CHOOSE_NEEDS_TTY: &str =
    "choosing needs a terminal. Use --pick N --yes, or -- '<command>' --yes (quote the whole command as one argument)";

/// Whether stdin and stdout are terminals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tty {
    Yes,
    No,
}

/// Whether the owner confirms the full text before it is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Confirm,
    Skip,
}

/// Where the command comes from.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The entry at this 1-based position of the offer.
    Pick(usize),
    /// The one argument typed after `--`, unchanged.
    Typed(String),
    /// The owner picks from the printed offer.
    Choose,
}

/// What `run` does, after the flags are checked.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub mode: Mode,
    pub ask: Ask,
}

/// The decision table: the flags and the terminal give one plan, or a usage error. Nothing is sent here.
pub(crate) fn plan(pick: Option<usize>, words: &[String], ask: Ask, tty: Tty) -> Result<Plan, Usage> {
    let mode = match (pick, words) {
        (Some(_), [_, ..]) => return Err(Usage::new("use --pick N or -- <command>, not both")),
        (Some(0), _) => return Err(Usage::new("--pick counts from 1")),
        (Some(n), []) => Mode::Pick(n),
        (None, [text]) if text.trim().is_empty() => return Err(Usage::new("the command is empty")),
        (None, [text]) => Mode::Typed(text.clone()),
        (None, []) => Mode::Choose,
        (None, _) if (ask, tty) == (Ask::Confirm, Tty::No) => return Err(Usage::new(MANY_NO_TERMINAL)),
        (None, _) => return Err(Usage::new(ONE_ARGUMENT)),
    };
    match (&mode, ask, tty) {
        (Mode::Choose, _, Tty::No) => Err(Usage::new(CHOOSE_NEEDS_TTY)),
        (_, Ask::Confirm, Tty::No) => Err(Usage::new("no terminal to confirm on. Add --yes to send without a prompt")),
        _ => Ok(Plan { mode, ask }),
    }
}

/// The 0-based index for a typed number from 1 to `len`. Anything else is a cancel.
pub(crate) fn parse_choice(line: &str, len: usize) -> Option<usize> {
    line.trim().parse::<usize>().ok().filter(|n| (1..=len).contains(n)).map(|n| n - 1)
}

/// True for a bare Enter, `y` or `Y`. End of input (`None`) and any other text cancel.
pub(crate) fn is_yes(answer: Option<&str>) -> bool {
    matches!(answer.map(str::trim), Some("" | "y" | "Y"))
}

/// One line of at most 256 bytes. `None` at end of input or on a read error.
fn read_answer(input: &mut impl BufRead) -> Option<String> {
    let mut line = String::new(); // no-mut: read_line fills it
    match input.read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.chars().take(256).collect()),
    }
}

fn offered(env: &HookEnv, id: &str) -> Result<Vec<String>, Failure> {
    let answer = current::call(env, "task.commands", &json!({"selector": id, "limit": OFFER_MAX}))?;
    let list = answer["commands"].as_array().map_or(&[][..], Vec::as_slice);
    Ok(list.iter().filter_map(|c| c["command"].as_str().map(str::to_owned)).collect())
}

/// Prints the offer and reads the choice. `None` is a cancel.
fn choose(prompt: &mut impl Write, input: &mut impl BufRead, commands: &[String]) -> Result<Option<String>, Failure> {
    for (i, command) in commands.iter().enumerate() {
        output::line(prompt, &format!("{}. {command}", i + 1))?;
    }
    output::line(prompt, "Number to send (Enter cancels):")?;
    let answer = read_answer(input);
    Ok(answer.and_then(|a| parse_choice(&a, commands.len())).and_then(|i| commands.get(i).cloned()))
}

/// Shows the full text and asks. True when the owner confirms.
fn confirm(prompt: &mut impl Write, input: &mut impl BufRead, task: &Value, command: &str) -> Result<bool, Failure> {
    let text = |k: &str| task[k].as_str().unwrap_or("").to_owned();
    output::line(prompt, &format!("Type into the Claude pane of {} ({}):", text("short_id"), text("title")))?;
    output::line(prompt, &format!("! {command}"))?;
    output::line(prompt, "Claude Code runs it in its own current directory.")?;
    output::line(prompt, &format!("start directory: {}", text("root_cwd")))?;
    output::line(prompt, "[Enter or y] Send   [anything else] Cancel")?;
    Ok(is_yes(read_answer(input).as_deref()))
}

/// The task, the text, and how to report the send.
struct Job<'a> {
    task: &'a Value,
    command: &'a str,
    ask: Ask,
    as_json: bool,
}

/// Confirms when asked, then sends. Questions go to `prompt` (stderr), the result to `out` (stdout).
fn confirm_and_send(
    out: &mut impl Write,
    prompt: &mut impl Write,
    input: &mut impl BufRead,
    job: &Job<'_>,
    sender: impl FnOnce() -> Result<Value, Failure>,
) -> Result<(), Failure> {
    if job.ask == Ask::Confirm && !confirm(prompt, input, job.task, job.command)? {
        return Ok(output::line(prompt, "Nothing sent.")?);
    }
    let answer = sender()?;
    let line = if job.as_json {
        answer.to_string()
    } else {
        format!("sent to {}: {}", job.task["short_id"].as_str().unwrap_or(""), job.command)
    };
    Ok(output::line(out, &line)?)
}

/// Sends one command to the task. A cancel prints one line to `prompt` and exits 0.
/// The picker and the questions always go to `prompt`, so `--json` leaves only the JSON on `out`.
///
/// # Errors
///
/// Fails when the task is unknown, `--pick` is past the offer, or the daemon refuses.
pub(crate) fn send(
    selector: &str,
    plan: Plan,
    as_json: bool,
    env: &HookEnv,
    input: &mut impl BufRead,
    streams: (&mut impl Write, &mut impl Write),
) -> Result<(), Failure> {
    let (out, prompt) = streams;
    let task = current::call(env, "task.get", &json!({"selector": selector}))?["task"].clone();
    let id = task["id"].as_str().unwrap_or(selector).to_owned();
    let source = if matches!(plan.mode, Mode::Typed(_)) { "typed" } else { "offer" };
    let chosen = match plan.mode {
        Mode::Typed(text) => Some(text),
        Mode::Pick(n) => {
            let list = offered(env, &id)?;
            match list.get(n - 1) {
                Some(command) => Some(command.clone()),
                None => return Err(format!("the offer has {} commands, so there is no number {n}", list.len()).into()),
            }
        }
        Mode::Choose => {
            let list = offered(env, &id)?;
            if list.is_empty() {
                return Ok(output::line(prompt, "No commands are offered for this task.")?);
            }
            choose(prompt, input, &list)?
        }
    };
    let Some(command) = chosen else { return Ok(output::line(prompt, "Nothing sent.")?) };
    let job = Job { task: &task, command: &command, ask: plan.ask, as_json };
    let sender = || current::call(env, "task.run", &json!({"selector": id, "command": command, "source": source}));
    confirm_and_send(out, prompt, input, &job, sender)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_decision_table() {
        use {Ask::*, Tty::*};
        let ok = |pick, w: &[&str], ask, tty| plan(pick, &words(w), ask, tty).unwrap();
        assert_eq!(ok(Some(2), &[], Skip, No), Plan { mode: Mode::Pick(2), ask: Skip });
        assert_eq!(ok(Some(1), &[], Confirm, Yes), Plan { mode: Mode::Pick(1), ask: Confirm });
        assert_eq!(ok(None, &["echo hi"], Skip, No), Plan { mode: Mode::Typed("echo hi".into()), ask: Skip });
        let odd = "echo \"a  b\" '$HOME'";
        assert_eq!(ok(None, &[odd], Skip, No), Plan { mode: Mode::Typed(odd.into()), ask: Skip });
        assert_eq!(ok(None, &["echo hi"], Confirm, Yes).ask, Confirm);
        assert_eq!(ok(None, &[], Confirm, Yes), Plan { mode: Mode::Choose, ask: Confirm });
        assert_eq!(ok(None, &[], Skip, Yes), Plan { mode: Mode::Choose, ask: Skip });
        let refused: [(Option<usize>, &[&str], Ask, Tty); 10] = [
            (Some(1), &[], Confirm, No),
            (None, &["echo hi"], Confirm, No),
            (None, &["echo", "hi"], Skip, Yes),
            (None, &["rm", "my file"], Skip, No),
            (None, &["rm", "my file"], Confirm, No),
            (None, &[], Skip, No),
            (None, &[], Confirm, No),
            (Some(0), &[], Skip, Yes),
            (Some(1), &["echo"], Skip, Yes),
            (None, &[" "], Skip, Yes),
        ];
        let many = plan(None, &words(&["echo", "hi"]), Skip, Yes).unwrap_err().to_string();
        let quiet = plan(None, &words(&["a", "b"]), Confirm, No).unwrap_err().to_string();
        assert!(quiet.contains("--yes") && quiet.contains("ONE quoted argument"), "{quiet}");
        assert!(many.contains("ONE argument") && many.contains("lobstah run -- 'rm"), "{many}");
        for (pick, w, ask, tty) in refused {
            assert!(plan(pick, &words(w), ask, tty).is_err(), "{pick:?} {w:?} {ask:?} {tty:?}");
        }
    }

    #[test]
    fn a_number_picks_and_anything_else_cancels() {
        assert_eq!(parse_choice("1\n", 3), Some(0));
        assert_eq!(parse_choice(" 3 ", 3), Some(2));
        for bad in ["", "\n", "0", "4", "-1", "x", "1 2", "1.5", "y"] {
            assert_eq!(parse_choice(bad, 3), None, "{bad:?}");
        }
    }

    #[test]
    fn only_enter_or_y_confirms() {
        for yes in ["\n", "\r\n", "y\n", "Y\n", " y "] {
            assert!(is_yes(Some(yes)), "{yes:?}");
        }
        for no in ["n\n", "yes please\n", "\u{1b}\n", "x"] {
            assert!(!is_yes(Some(no)), "{no:?}");
        }
        assert!(!is_yes(None));
    }

    #[test]
    fn end_of_input_is_no_answer() {
        assert_eq!(read_answer(&mut "".as_bytes()), None);
        assert_eq!(read_answer(&mut "\nrest".as_bytes()).as_deref(), Some("\n"));
    }

    #[test]
    fn the_prompt_shows_the_full_text_and_the_directory() {
        let task = json!({"short_id": "ab12", "title": "proj", "root_cwd": "/w/proj"});
        let mut out = Vec::new(); // no-mut: the prompt writes into it
        assert!(confirm(&mut out, &mut "\n".as_bytes(), &task, "echo \"a  b\"; ls | wc").unwrap());
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("! echo \"a  b\"; ls | wc\n")
                && text.contains("start directory: /w/proj")
                && text.contains("ab12")
        );
        assert!(text.contains("its own current directory") && !text.contains("working directory"));
        assert!(!confirm(&mut Vec::new(), &mut "".as_bytes(), &task, "x").unwrap());
    }

    #[test]
    fn the_choice_prints_a_numbered_offer() {
        let list = words(&["make test", "ls"]);
        let mut out = Vec::new(); // no-mut: the prompt writes into it
        assert_eq!(choose(&mut out, &mut "2\n".as_bytes(), &list).unwrap().as_deref(), Some("ls"));
        assert!(String::from_utf8(out).unwrap().starts_with("1. make test\n2. ls\n"));
        assert_eq!(choose(&mut Vec::new(), &mut "\n".as_bytes(), &list).unwrap(), None);
        assert_eq!(choose(&mut Vec::new(), &mut "9\n".as_bytes(), &list).unwrap(), None);
    }

    #[test]
    fn the_questions_go_to_the_prompt_writer_and_only_the_result_to_stdout() {
        let task = json!({"short_id": "ab12", "title": "proj", "root_cwd": "/w/proj"});
        for as_json in [false, true] {
            let job = Job { task: &task, command: "echo hi", ask: Ask::Confirm, as_json };
            let (mut out, mut prompt) = (Vec::new(), Vec::new()); // no-mut: the helper writes into them
            let sent = || Ok(json!({"sent": true}));
            confirm_and_send(&mut out, &mut prompt, &mut "\n".as_bytes(), &job, sent).unwrap();
            let (out, prompt) = (String::from_utf8(out).unwrap(), String::from_utf8(prompt).unwrap());
            let want = if as_json { "{\"sent\":true}\n" } else { "sent to ab12: echo hi\n" };
            assert_eq!(out, want);
            assert!(prompt.contains("! echo hi") && !prompt.contains("sent"), "{prompt}");
        }
        let job = Job { task: &task, command: "x", ask: Ask::Confirm, as_json: true };
        let (mut out, mut prompt) = (Vec::new(), Vec::new()); // no-mut: the helper writes into them
        confirm_and_send(&mut out, &mut prompt, &mut "n\n".as_bytes(), &job, || Err("no call".into())).unwrap();
        assert!(out.is_empty());
        assert!(String::from_utf8(prompt).unwrap().ends_with("Nothing sent.\n"));
    }
}
