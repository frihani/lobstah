//! `lobstah keep`: make the folder and `task.md` of a task, and print the folder path.

use std::error::Error;
use std::io::Write;

use clap::Args;
use serde_json::json;

use lobstah_claude::hooks::HookEnv;

use crate::current;
use crate::output;
use crate::run_cmd::Usage;

type Failure = Box<dyn Error>;

/// The arguments of `keep`.
#[derive(Args, Debug)]
pub struct KeepArgs {
    /// Print JSON: task_id, task_path and created
    #[arg(long)]
    json: bool,
    /// Task id, short id, slug or part of the title. The default is the task of this terminal
    #[arg(num_args = 0..)]
    task: Vec<String>,
}

fn selector(args: &KeepArgs, env: &HookEnv) -> Result<String, Failure> {
    match (args.task.join(" "), env.task_id.as_str()) {
        (given, _) if !given.trim().is_empty() => Ok(given),
        (_, id) if !id.is_empty() => Ok(id.to_owned()),
        _ => Err(Usage::new("name a task, or run this inside a Lobstah terminal (LOBSTAH_TASK_ID is not set)").into()),
    }
}

/// Runs `lobstah keep`.
///
/// # Errors
///
/// Fails with [`Usage`] without a task, and with the daemon error otherwise.
pub fn run(args: &KeepArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    let words = args.task.join(" ");
    let task = if words.trim().is_empty() && !env.task_id.is_empty() {
        current::current_task(env)?
    } else {
        selector(args, env)?
    };
    let got = current::call(env, "task.keep", &json!({"selector": task}))?;
    if args.json {
        let view = json!({"task_id": got["task_id"], "task_path": got["task_path"], "created": got["created"]});
        return Ok(output::line(out, &view.to_string())?);
    }
    Ok(output::line(out, got["task_path"].as_str().unwrap_or(""))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(task: &[&str]) -> KeepArgs {
        KeepArgs { json: false, task: task.iter().map(|s| (*s).to_owned()).collect() }
    }

    #[test]
    fn the_selector_is_the_words_else_the_terminal_task() {
        let env = |id: &str| HookEnv { task_id: id.to_owned(), ..HookEnv::default() };
        assert_eq!(selector(&args(&["a", "b"]), &env("t1")).unwrap(), "a b");
        assert_eq!(selector(&args(&[]), &env("t1")).unwrap(), "t1");
        assert!(selector(&args(&[]), &env("")).unwrap_err().is::<Usage>());
    }
}
