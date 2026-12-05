//! `lobstah run --list`: the `! command` lines in a task's recent replies. Running a command is not built yet.

use std::error::Error;
use std::fmt;
use std::io::Write;

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;

use crate::current;
use crate::output;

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
    /// Print the offered commands and run nothing
    #[arg(long)]
    list: bool,
    /// Print JSON
    #[arg(long, requires = "list")]
    json: bool,
    /// Offer up to N commands, from 1 to 10. The default is 3
    #[arg(long, requires = "list", value_name = "N")]
    limit: Option<usize>,
    /// Task id, short id, slug or part of the title. The default is the task of this terminal
    #[arg(requires = "list", num_args = 0..)]
    task: Vec<String>,
    /// A command to run. Not built yet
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
/// Fails with [`Usage`] without `--list` or without a task, and with the daemon error otherwise.
pub fn run(args: &RunArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    if !args.list {
        return Err(
            Usage("running a command is not built yet. Use `lobstah run --list` to see the offered commands").into()
        );
    }
    let task = if args.task.join(" ").trim().is_empty() && !env.task_id.is_empty() {
        current::current_task(env)?
    } else {
        selector(args, env)?
    };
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

    #[test]
    fn without_list_nothing_is_called_and_the_error_is_a_usage_error() {
        let no_list = RunArgs { list: false, ..args(&[]) };
        let got = run(&no_list, &env("t1"), &mut Vec::new()).unwrap_err();
        assert!(got.is::<Usage>() && got.to_string().contains("not built yet"));
    }
}
