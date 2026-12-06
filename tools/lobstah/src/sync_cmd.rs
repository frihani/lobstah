//! `lobstah sync`: match recorded runtime state to the live tmux sessions (SPEC sections 32.4 and 78).

use std::error::Error;
use std::io::Write;

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;

use crate::current;
use crate::output;

type Failure = Box<dyn Error>;

/// The arguments of `sync`.
#[derive(Args, Debug)]
pub struct SyncArgs {
    /// Print the daemon result as indented JSON
    #[arg(long)]
    json: bool,
    /// Report what would change and change nothing
    #[arg(long)]
    dry_run: bool,
}

fn task_lines(list: &Value) -> Vec<String> {
    list.as_array()
        .map(|tasks| {
            tasks
                .iter()
                .map(|t| format!("  {}  {}", t["short_id"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or("")))
                .collect()
        })
        .unwrap_or_default()
}

/// The text for a daemon result (SPEC 78.2 rules 3 to 8).
fn text(got: &Value) -> String {
    let dry = got["dry_run"].as_bool() == Some(true);
    let interrupted = task_lines(&got["interrupted"]);
    let contradictions: Vec<&str> =
        got["contradictions"].as_array().map(|l| l.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if interrupted.is_empty() && contradictions.is_empty() {
        return "Nothing to sync. Everything already matches live reality.".to_owned();
    }
    let moved = if interrupted.is_empty() {
        Vec::new()
    } else {
        let verb = if dry { "would move" } else { "moved" };
        let head = format!("{} task(s) {verb} out of LIVE -- their session ended:", interrupted.len());
        [head].into_iter().chain(interrupted).chain(["Run `lobstah recover` on each.".to_owned()]).collect()
    };
    let worth = if contradictions.is_empty() {
        Vec::new()
    } else {
        ["".to_owned(), "Worth a look (not changed automatically):".to_owned()]
            .into_iter()
            .chain(contradictions.iter().map(|c| format!("  - {c}")))
            .collect()
    };
    moved.into_iter().chain(worth).collect::<Vec<_>>().join("\n")
}

/// Runs `lobstah sync`. Exit 0 whatever it finds.
///
/// # Errors
///
/// Fails with the daemon error.
pub fn run(args: &SyncArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    let got = current::call(env, "task.sync", &json!({"dry_run": args.dry_run}))?;
    let shown = if args.json { serde_json::to_string_pretty(&got)? } else { text(&got) };
    Ok(output::line(out, &shown)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_result_prints_the_nothing_line() {
        assert_eq!(text(&json!({})), "Nothing to sync. Everything already matches live reality.");
        assert_eq!(text(&json!({"dry_run": true})), "Nothing to sync. Everything already matches live reality.");
    }

    #[test]
    fn interrupted_tasks_print_a_count_the_lines_and_the_hint() {
        let got = json!({"interrupted": [{"short_id": "a1b2c3", "title": "T"}]});
        assert_eq!(
            text(&got),
            "1 task(s) moved out of LIVE -- their session ended:\n  a1b2c3  T\nRun `lobstah recover` on each."
        );
        let dry = json!({"dry_run": true, "interrupted": [{"short_id": "a1b2c3", "title": "T"}]});
        assert!(text(&dry).starts_with("1 task(s) would move out of LIVE"));
    }

    #[test]
    fn contradictions_print_after_a_blank_line() {
        let got = json!({"contradictions": ["one", "two"]});
        assert_eq!(text(&got), "\nWorth a look (not changed automatically):\n  - one\n  - two");
    }
}
