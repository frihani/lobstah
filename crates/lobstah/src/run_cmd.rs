//! `lobstah run`: lists the `! command` lines in a task's recent replies, or types one into the task's Claude pane.

use std::error::Error;
use std::fmt;
use std::io::{BufReader, IsTerminal, Read, Write};

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;

use crate::current;
use crate::output;
use crate::run_send::{self, Ask, Tty};

type Failure = Box<dyn Error>;

/// A wrong use of the command. The CLI exits 2 for it.
#[derive(Debug)]
pub struct Usage(&'static str);

impl fmt::Display for Usage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl Usage {
    pub(crate) const fn new(text: &'static str) -> Self {
        Self(text)
    }
}

impl Error for Usage {}

/// The arguments of `run`.
#[derive(Args, Debug)]
pub struct RunArgs {
    /// Print the offered commands and send nothing
    #[arg(long, conflicts_with_all = ["pick", "yes", "command"])]
    list: bool,
    /// Print JSON
    #[arg(long)]
    json: bool,
    /// With --list: offer up to N commands, from 1 to 10. The default is 3
    #[arg(long, requires = "list", value_name = "N")]
    limit: Option<usize>,
    /// Send entry N of the offer (counted from 1, offer of up to 10 commands)
    #[arg(long, value_name = "N", conflicts_with = "command")]
    pick: Option<usize>,
    /// Send without asking for confirmation. Needed when there is no terminal
    #[arg(long, short = 'y')]
    yes: bool,
    /// Task id, short id, slug or part of the title. The default is the task of this terminal
    #[arg(num_args = 0..)]
    task: Vec<String>,
    /// A command to send, as ONE argument: quote the whole command, e.g. -- 'rm "my file"'. It is typed into the
    /// task's Claude pane as `! command`, and Claude Code runs it in its own current directory. Not allowed while Claude is working
    #[arg(last = true)]
    command: Vec<String>,
}

/// The selector: the words given, else `LOBSTAH_TASK_ID`.
fn selector(args: &RunArgs, env: &HookEnv) -> Result<String, Failure> {
    match (args.task.join(" "), env.task_id.as_str()) {
        (given, _) if !given.trim().is_empty() => Ok(given),
        (_, id) if !id.is_empty() => Ok(id.to_owned()),
        _ => Err(Usage("name a task, or run this inside a Lobstah terminal (LOBSTAH_TASK_ID is not set)").into()),
    }
}

/// The lines to print: the commands, or one JSON array of `{id, command}`.
fn lines(commands: &Value, as_json: bool) -> Vec<String> {
    let items = commands.as_array().map_or(&[][..], Vec::as_slice);
    if as_json {
        return vec![commands.to_string()];
    }
    items.iter().filter_map(|c| c["command"].as_str().map(str::to_owned)).collect()
}

/// Runs `lobstah run`.
///
/// # Errors
///
/// Fails with [`Usage`] for a wrong use or a missing task, and with the daemon error otherwise.
pub fn run(
    args: &RunArgs,
    env: &HookEnv,
    input: &mut impl Read,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<(), Failure> {
    let plan = if args.list {
        None
    } else {
        let tty = if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() { Tty::Yes } else { Tty::No };
        let ask = if args.yes { Ask::Skip } else { Ask::Confirm };
        Some(run_send::plan(args.pick, &args.command, ask, tty)?)
    };
    let task = if args.task.join(" ").trim().is_empty() && !env.task_id.is_empty() {
        current::current_task(env)?
    } else {
        selector(args, env)?
    };
    if let Some(plan) = plan {
        return run_send::send(&task, plan, args.json, env, &mut BufReader::new(input), (out, err));
    }
    let mut params = json!({"selector": task}); // no-mut: the limit is added when given
    if let (Some(limit), Some(map)) = (args.limit, params.as_object_mut()) {
        map.insert("limit".to_owned(), json!(limit));
    }
    let answer = current::call(env, "task.commands", &params)?;
    for line in lines(&answer["commands"], args.json) {
        output::line(out, &line)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(task: &[&str]) -> RunArgs {
        RunArgs {
            list: true,
            json: false,
            limit: None,
            pick: None,
            yes: false,
            task: task.iter().map(|s| (*s).to_owned()).collect(),
            command: vec![],
        }
    }

    fn env(id: &str) -> HookEnv {
        HookEnv { task_id: id.to_owned(), ..HookEnv::default() }
    }

    #[test]
    fn the_selector_is_the_words_else_the_terminal_task() {
        assert_eq!(selector(&args(&["a", "b"]), &env("t1")).unwrap(), "a b");
        assert_eq!(selector(&args(&[]), &env("t1")).unwrap(), "t1");
        assert_eq!(selector(&args(&["  "]), &env("t1")).unwrap(), "t1");
        assert!(selector(&args(&[]), &env("")).unwrap_err().is::<Usage>());
    }

    #[test]
    fn text_is_one_command_per_line_and_json_is_one_array() {
        let list = json!([{"id": "1", "command": "make test"}, {"id": "2", "command": "ls"}]);
        assert_eq!(lines(&list, false), ["make test", "ls"]);
        assert_eq!(lines(&list, true), [list.to_string()]);
        assert!(lines(&json!([]), false).is_empty());
    }
}
