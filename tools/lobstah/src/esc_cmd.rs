//! `lobstah esc`: interrupt the current turn of a task (SPEC sections 31.3 and 77).

use std::error::Error;
use std::io::{Read, Write};

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;

use crate::current;
use crate::output;
use crate::picker::select::Pick;
use crate::picker::tty::StdTty;
use crate::stop_cmd::selector_or_full;

type Failure = Box<dyn Error>;

/// The arguments of `esc`.
#[derive(Args, Debug)]
pub struct EscArgs {
    /// Print the daemon result as JSON
    #[arg(long)]
    json: bool,
    /// Press Ctrl-C if the session is live, then stop and resume it. Use it when the session hangs
    #[arg(long)]
    restart: bool,
    /// Task id, short id, slug or part of the title. The default is the task of this terminal
    #[arg(num_args = 0..)]
    task: Vec<String>,
}

/// The text for a daemon result. The wording follows the returned turn.
fn text(got: &Value) -> String {
    let title = got["title"].as_str().unwrap_or("");
    if got["already_idle"].as_bool() == Some(true) {
        format!("{title} has no working turn to interrupt.")
    } else if got["restarted"].as_bool() == Some(true) {
        format!("Restarted: {title}\n  Send an instruction when it is up.")
    } else if got["turn"].as_str() == Some("WORKING") {
        format!("Sent Ctrl-C to: {title}\n  The turn is still working.")
    } else {
        format!("Interrupted: {title}\n  Ready for your next instruction.")
    }
}

/// Runs `lobstah esc`. It returns at once. `--restart` stops and resumes the session.
///
/// # Errors
///
/// Fails with the daemon error, and with the empty-list text when no task can be picked.
pub fn run(
    args: &EscArgs,
    env: &HookEnv,
    terminal: bool,
    (stdin, out): (&mut impl Read, &mut impl Write),
) -> Result<(), Failure> {
    let rpc = |m: &str, p: &Value| current::call(env, m, p);
    let io = (&mut *stdin, &mut *out);
    let Some(selector) = selector_or_full(Pick::Esc, &args.task, env, rpc, io, (terminal, StdTty::open))? else {
        return Ok(());
    };
    let got = current::call(env, "task.esc", &json!({"selector": selector, "restart": args.restart}))?;
    let shown = if args.json { got.to_string() } else { text(&got) };
    Ok(output::line(out, &shown)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_follows_the_result() {
        assert_eq!(text(&json!({"title": "T", "already_idle": true})), "T has no working turn to interrupt.");
        assert_eq!(
            text(&json!({"title": "T", "restarted": true})),
            "Restarted: T\n  Send an instruction when it is up."
        );
        assert_eq!(
            text(&json!({"title": "T", "turn": "WAITING"})),
            "Interrupted: T\n  Ready for your next instruction."
        );
        assert_eq!(text(&json!({"title": "T"})), "Interrupted: T\n  Ready for your next instruction.");
        assert_eq!(
            text(&json!({"title": "T", "turn": "WORKING", "already_idle": false, "restarted": false})),
            "Sent Ctrl-C to: T\n  The turn is still working."
        );
    }
}
