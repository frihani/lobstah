//! `done --current` and `archive --current`: act on the task of this terminal.
//!
//! A managed session has `LOBSTAH_TASK_ID` in its environment, which `main` reads into `HookEnv`.
//! The `Ctrl-b D` popup runs `done --current`.

use std::error::Error;
use std::io::{BufRead, Read, Write};

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;
use lobstah_rpc as rpc;

use std::time::Duration;

use crate::cli::{Verb, call as default_call, finish, finish_lines};
use crate::output;
use crate::paths::Dirs;
use crate::picker::select::{Pick, pick_id};

type Failure = Box<dyn Error>;

/// The arguments of `done` and `archive`.
#[derive(Args, Debug)]
pub struct Lifecycle {
    /// Task id, short id, slug or part of the title
    #[arg(conflicts_with = "current", num_args = 1..)]
    task: Vec<String>,
    /// Use the task of this terminal (`LOBSTAH_TASK_ID`)
    #[arg(long)]
    current: bool,
    /// Stop the task even when Claude is working
    #[arg(long)]
    force: bool,
}

/// The task id of this terminal. It must match a task id exactly.
fn current_id(env: &HookEnv) -> Result<&str, Failure> {
    if env.task_id.is_empty() {
        Err("--current works only inside a Lobstah terminal, and LOBSTAH_TASK_ID is not set".into())
    } else {
        Ok(&env.task_id)
    }
}

/// The id of the task of this terminal, checked against the task list by exact id.
/// An id that names no task fails, so the id text can never match another task by title.
pub(crate) fn current_task(env: &HookEnv) -> Result<String, Failure> {
    let id = current_id(env)?;
    let task = pick(&call(env, "task.list", &json!({"all": true}))?, id)?;
    Ok(task["id"].as_str().unwrap_or(id).to_owned())
}

/// Calls the daemon on the socket the terminal names, else on the default socket.
pub(crate) fn call(env: &HookEnv, method: &str, params: &Value) -> Result<Value, Failure> {
    match &env.socket {
        Some(socket) => Ok(rpc::call(socket, method, params)?),
        None => default_call(method, params),
    }
}

/// Like [`call`], with `timeout` for each read and write on the socket.
pub(crate) fn call_timeout(env: &HookEnv, method: &str, params: &Value, timeout: Duration) -> Result<Value, Failure> {
    let socket = match &env.socket {
        Some(socket) => socket.clone(),
        None => Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir())?.socket()?,
    };
    Ok(rpc::call_timeout(&socket, method, params, timeout)?)
}

fn method(verb: Verb) -> &'static str {
    match verb {
        Verb::Done => "task.complete",
        Verb::Archive => "task.archive",
        Verb::Reopen => "task.reopen",
    }
}

/// True only when the next input is a bare Enter. End of input, Esc and any text cancel.
fn confirmed(input: &mut impl Read) -> bool {
    // no-mut: read_until fills the buffer. One read of at most 256 bytes ends at the first newline.
    let mut line = Vec::new();
    let _ = std::io::BufReader::new(input.take(256)).read_until(b'\n', &mut line);
    line == b"\n" || line == b"\r\n"
}

/// The task whose id is exactly `id`. A short id, slug or title part does not match.
fn pick(list: &Value, id: &str) -> Result<Value, Failure> {
    let found = list["tasks"].as_array().and_then(|all| all.iter().find(|t| t["id"].as_str() == Some(id)));
    found.cloned().ok_or_else(|| format!("no task has the id {id}").into())
}

/// The confirmation text, from the spec section "Inside a managed Claude terminal".
fn prompt_lines(task: &Value, verb: Verb) -> Vec<String> {
    let text = |k: &str| task[k].as_str().unwrap_or("").to_owned();
    let (head, action) =
        if matches!(verb, Verb::Archive) { ("Archive task", "archive") } else { ("Complete task", "mark done") };
    let working = task["turn"].as_str() == Some("WORKING");
    let choice = if working {
        format!("[Enter] Stop Claude and {action}   [Esc] Cancel")
    } else {
        format!("[Enter] {}   [Esc] Cancel", if action == "archive" { "Archive" } else { "Mark done" })
    };
    let warning = working.then(|| "Claude is still working. Stopping it may leave a file half-written.".to_owned());
    [
        Some(head.to_owned()),
        Some(String::new()),
        Some(text("title")),
        Some(String::new()),
        Some(format!("State: {} {}", text("lifecycle"), text("turn"))),
        Some(format!("Last activity: {}", text("updated_at"))),
        warning,
        Some(String::new()),
        Some(choice),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Shows the task and reads the answer. True only for a bare Enter.
fn ask(out: &mut impl Write, input: &mut impl Read, task: &Value, verb: Verb) -> Result<bool, Failure> {
    for line in prompt_lines(task, verb) {
        output::line(out, &line)?;
    }
    let yes = confirmed(input);
    if !yes {
        output::line(out, "Nothing changed.")?;
    }
    Ok(yes)
}

/// The selector words, else the task the user picks. `None` is a cancel: print nothing, exit 0.
fn selector_of(
    verb: Verb,
    words: &[String],
    env: &HookEnv,
    (terminal, (input, out)): (bool, (&mut impl Read, &mut impl Write)),
) -> Result<Option<String>, Failure> {
    if !words.is_empty() {
        return Ok(Some(words.join(" ")));
    }
    if !terminal {
        return Err("name a task, or run this in a terminal to pick one. Nothing was read".into());
    }
    let kind = match verb {
        Verb::Done => Pick::Done,
        Verb::Archive => Pick::Archive,
        Verb::Reopen => Pick::Reopen,
    };
    pick_id(kind, |m, p| call(env, m, p), input, out, &env.task_id)
}

/// Runs `reopen`. With no task words the user picks from the finished tasks.
///
/// # Errors
///
/// Fails when no task can be picked or the daemon refuses.
pub fn reopen(
    words: &[String],
    env: &HookEnv,
    terminal: bool,
    (input, out): (&mut impl Read, &mut impl Write),
) -> Result<(), Failure> {
    let Some(selector) = selector_of(Verb::Reopen, words, env, (terminal, (&mut *input, &mut *out)))? else {
        return Ok(());
    };
    finish(out, Verb::Reopen, &selector, false)
}

/// Runs `done` or `archive`.
///
/// For the current task, every call shows the task and needs a bare Enter, unless `--force` is set.
/// A cancel exits 0 and changes nothing. Without `--current` the call is the plain `done <task>`.
///
/// # Errors
///
/// Fails when `--current` has no task in the environment or the id names no task,
/// or when the daemon refuses or cannot be reached.
pub(crate) fn run(
    verb: Verb,
    args: &Lifecycle,
    env: &HookEnv,
    terminal: bool,
    (input, out): (&mut impl Read, &mut impl Write),
) -> Result<(), Failure> {
    let force = args.force;
    if !args.current {
        let Some(selector) = selector_of(verb, &args.task, env, (terminal, (&mut *input, &mut *out)))? else {
            return Ok(());
        };
        return finish(out, verb, &selector, force);
    }
    let id = current_id(env)?;
    let task = pick(&call(env, "task.list", &json!({"all": true}))?, id)?;
    if !force && !ask(out, input, &task, verb)? {
        return Ok(());
    }
    let working = task["turn"].as_str() == Some("WORKING");
    let result = call(env, method(verb), &json!({"selector": id, "force": force || working}))?;
    for line in finish_lines(verb, &result) {
        output::line(out, &line)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Wrap {
        #[command(flatten)]
        args: Lifecycle,
    }

    fn parse(argv: &[&str]) -> Lifecycle {
        Wrap::parse_from(std::iter::once("x").chain(argv.iter().copied())).args
    }

    fn refused(argv: &[&str]) -> bool {
        Wrap::try_parse_from(std::iter::once("x").chain(argv.iter().copied())).is_err()
    }

    #[test]
    fn current_and_a_task_are_exclusive_and_no_argument_is_a_pick() {
        assert!(parse(&["--current"]).task.is_empty());
        assert_eq!(parse(&["ab12", "cd"]).task, ["ab12", "cd"]);
        assert!(refused(&["--current", "ab12"]) && refused(&["ab12", "--current"]) && !refused(&[]));
        assert!(parse(&["--current", "--force"]).force);
    }

    #[test]
    fn only_a_bare_enter_confirms() {
        for (input, want) in [
            ("\n", true),
            ("\r\n", true),
            ("", false),
            ("n\n", false),
            ("\u{1b}\n", false),
            ("\u{1b}", false),
            (" \n", false),
        ] {
            assert_eq!(confirmed(&mut input.as_bytes()), want, "{input:?}");
        }
        assert!(confirmed(&mut "\nmore".as_bytes()));
        assert!(!confirmed(&mut "y".repeat(1000).as_bytes()));
    }

    #[test]
    fn the_current_task_comes_from_the_environment_only() {
        let env = HookEnv { task_id: "t1".to_owned(), ..HookEnv::default() };
        assert_eq!(current_id(&env).unwrap(), "t1");
        let msg = current_id(&HookEnv::default()).unwrap_err().to_string();
        assert!(msg.contains("LOBSTAH_TASK_ID") && !msg.contains('\n'), "{msg}");
    }

    #[test]
    fn a_missing_task_in_the_environment_fails_before_any_call() {
        let sink = crate::output::sink::Sink::default();
        let r =
            run(Verb::Done, &parse(&["--current"]), &HookEnv::default(), false, (&mut std::io::empty(), &mut &sink));
        assert!(r.is_err());
        assert_eq!(sink.text(), "");
    }

    fn task(turn: &str) -> Value {
        json!({"id": "abc-123", "title": "AcmeCo guard", "lifecycle": "OPEN", "turn": turn, "updated_at": "2026-01-02T03:04:05Z"})
    }

    #[test]
    fn the_prompt_shows_title_state_and_last_activity_and_the_choice() {
        let text = prompt_lines(&task("WAITING"), Verb::Done).join("\n");
        for want in ["Complete task", "AcmeCo guard", "State: OPEN WAITING", "Last activity: 2026-01-02T03:04:05Z"] {
            assert!(text.contains(want), "{text}");
        }
        assert!(text.ends_with("[Enter] Mark done   [Esc] Cancel") && !text.contains("still working"), "{text}");
        let archive = prompt_lines(&task("WAITING"), Verb::Archive).join("\n");
        assert!(
            archive.starts_with("Archive task") && archive.ends_with("[Enter] Archive   [Esc] Cancel"),
            "{archive}"
        );
    }

    #[test]
    fn a_working_turn_gets_the_stronger_prompt() {
        let text = prompt_lines(&task("WORKING"), Verb::Done).join("\n");
        assert!(
            text.contains("Claude is still working") && text.contains("[Enter] Stop Claude and mark done"),
            "{text}"
        );
    }

    #[test]
    fn only_the_exact_id_picks_a_task() {
        let list = json!({"tasks": [task("WAITING")]});
        assert_eq!(pick(&list, "abc-123").unwrap()["title"], "AcmeCo guard");
        for other in ["abc", "AcmeCo", "acmeco-guard", "", "abc-1234"] {
            let msg = pick(&list, other).unwrap_err().to_string();
            assert!(msg.contains("no task has the id") && !msg.contains('\n'), "{msg}");
        }
    }

    #[test]
    fn a_cancel_prints_one_line_and_asks_nothing_more() {
        for answer in ["", "n\n", "\u{1b}\n"] {
            let sink = crate::output::sink::Sink::default();
            assert!(!ask(&mut &sink, &mut answer.as_bytes(), &task("WAITING"), Verb::Done).unwrap());
            assert!(sink.text().ends_with("Nothing changed.\n"), "{}", sink.text());
        }
        let sink = crate::output::sink::Sink::default();
        assert!(ask(&mut &sink, &mut "\n".as_bytes(), &task("WAITING"), Verb::Done).unwrap());
        assert!(!sink.text().contains("Nothing changed"));
    }

    #[test]
    fn the_methods_follow_the_verb() {
        assert_eq!(method(Verb::Done), "task.complete");
        assert_eq!(method(Verb::Archive), "task.archive");
    }
}
