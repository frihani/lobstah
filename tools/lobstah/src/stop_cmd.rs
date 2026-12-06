//! `lobstah stop`: end the Claude runtime of a task and keep the task open (SPEC section 31).

use std::error::Error;
use std::io::Write;

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;

use crate::current;
use crate::output;
use crate::run_cmd::Usage;

type Failure = Box<dyn Error>;

/// The arguments of `stop`.
#[derive(Args, Debug)]
pub struct StopArgs {
    /// Print the daemon result as JSON
    #[arg(long)]
    json: bool,
    /// Task id, short id, slug or part of the title. The default is the task of this terminal
    #[arg(num_args = 0..)]
    task: Vec<String>,
}

/// The selector words, else the id of this terminal's task, else a usage error.
pub(crate) fn pick_selector(words: &[String], env: &HookEnv) -> Result<String, Failure> {
    let given = words.join(" ");
    if !given.trim().is_empty() {
        Ok(given)
    } else if env.task_id.is_empty() {
        Err(Usage::new("name a task, or run this inside a Lobstah terminal (LOBSTAH_TASK_ID is not set)").into())
    } else {
        current::current_task(env)
    }
}

/// The two lines to print for a daemon result.
fn text(got: &Value) -> String {
    let title = got["title"].as_str().unwrap_or("");
    if got["already_stopped"].as_bool() == Some(true) {
        return format!("{title} has no running Claude.");
    }
    let lifecycle = got["lifecycle"].as_str().unwrap_or("").to_lowercase();
    format!("Stopped Claude for: {title}\n  The task is still {lifecycle}. `lobstah attach` resumes it.")
}

/// Runs `lobstah stop`. It never asks: the task stays open and resumes later.
///
/// # Errors
///
/// Fails with [`Usage`] without a task, and with the daemon error otherwise.
pub fn run(args: &StopArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    let selector = pick_selector(&args.task, env)?;
    let got = current::call(env, "task.stop", &json!({"selector": selector}))?;
    let shown = if args.json { got.to_string() } else { text(&got) };
    Ok(output::line(out, &shown)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(id: &str) -> HookEnv {
        HookEnv { task_id: id.to_owned(), ..HookEnv::default() }
    }

    #[test]
    fn the_words_win_and_no_task_is_a_usage_error() {
        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(pick_selector(&words(&["a", "b"]), &env("t1")).unwrap(), "a b");
        assert!(pick_selector(&words(&[]), &env("")).unwrap_err().is::<Usage>());
        assert!(pick_selector(&words(&["  "]), &env("")).unwrap_err().is::<Usage>());
    }

    #[test]
    fn the_text_follows_the_result() {
        let stopped = json!({"title": "T", "lifecycle": "OPEN", "already_stopped": false});
        assert_eq!(text(&stopped), "Stopped Claude for: T\n  The task is still open. `lobstah attach` resumes it.");
        assert_eq!(
            text(&json!({"title": "T", "lifecycle": "OPEN", "already_stopped": true})),
            "T has no running Claude."
        );
        assert!(text(&json!({"title": "T", "lifecycle": "DONE"})).starts_with("Stopped Claude for: T"));
    }
}
