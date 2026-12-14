//! `lobstah stop`: end the Claude runtime of a task and keep the task open (SPEC section 31).

use std::error::Error;
use std::io::{Read, Write};

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;

use crate::current;
use crate::output;
use crate::picker::entry::pick_opened;
use crate::picker::select::Pick;
use crate::picker::tty::{StdTty, Tty};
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

/// Like [`pick_selector`]. With no task named and none in the environment, a terminal lets the user pick one.
/// With no terminal that is the usage error, and nothing is called or read. `None` is a cancel: exit 0.
/// `terminal` is whether stdin is a terminal. `open` opens the screen for the full picker.
pub(crate) fn selector_or_full<T: Tty>(
    kind: Pick,
    words: &[String],
    env: &HookEnv,
    rpc: impl Fn(&str, &Value) -> Result<Value, Failure>,
    io: (&mut impl Read, &mut impl Write),
    (terminal, open): (bool, impl FnOnce() -> Option<T>),
) -> Result<Option<String>, Failure> {
    match pick_selector(words, env) {
        Err(e) if e.is::<Usage>() && terminal => {
            let task = pick_opened(kind, &rpc, io, open)?;
            Ok(task.map(|t| t["id"].as_str().unwrap_or("").to_owned()))
        }
        got => got.map(Some),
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
/// Fails with the daemon error, and with the empty-list text when no task can be picked.
pub fn run(
    args: &StopArgs,
    env: &HookEnv,
    terminal: bool,
    (stdin, out): (&mut impl Read, &mut impl Write),
) -> Result<(), Failure> {
    let rpc = |m: &str, p: &Value| current::call(env, m, p);
    let io = (&mut *stdin, &mut *out);
    let Some(selector) = selector_or_full(Pick::Stop, &args.task, env, rpc, io, (terminal, StdTty::open))? else {
        return Ok(());
    };
    let got = current::call(env, "task.stop", &json!({"selector": selector}))?;
    let shown = if args.json { got.to_string() } else { text(&got) };
    Ok(output::line(out, &shown)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picker::testkit::{Ev, Fake};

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

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| (*s).to_owned()).collect()
    }

    fn list() -> Value {
        json!({"tasks": [
            {"id": "t-a", "title": "A", "lifecycle": "OPEN", "turn": "IDLE", "runtime": "NONE", "updated_at": "2026-01-01T00:00:00Z"},
            {"id": "t-b", "title": "B", "lifecycle": "OPEN", "turn": "IDLE", "runtime": "NONE", "updated_at": "2026-01-01T00:00:00Z"}
        ]})
    }

    struct NoRead;

    impl Read for NoRead {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            panic!("stdin was read")
        }
    }

    fn pick_with(w: &[&str], e: &HookEnv, list: &Value, input: &str) -> (Result<Option<String>, Failure>, String) {
        let mut out = Vec::new(); // no-mut: the picker writes here
        let rpc = |_: &str, _: &Value| -> Result<Value, Failure> { Ok(list.clone()) };
        let open = || None::<Fake>;
        let got = selector_or_full(Pick::Stop, &words(w), e, rpc, (&mut input.as_bytes(), &mut out), (true, open));
        (got, String::from_utf8_lossy(&out).into_owned())
    }

    #[test]
    fn with_no_task_and_no_environment_the_user_picks_one() {
        let (got, out) = pick_with(&[], &env(""), &list(), "2\n");
        assert_eq!(got.unwrap().as_deref(), Some("t-b"));
        assert!(out.starts_with("Stop Claude for which task?\n"), "{out}");
    }

    #[test]
    fn words_win_and_no_list_is_asked() {
        let rpc = |_: &str, _: &Value| -> Result<Value, Failure> { Err("daemon asked".into()) };
        let mut out = Vec::new(); // no-mut: the picker writes here
        let io = (&mut "".as_bytes(), &mut out);
        let got = selector_or_full(Pick::Stop, &words(&["a", "b"]), &env(""), rpc, io, (true, || None::<Fake>));
        assert_eq!(got.unwrap().as_deref(), Some("a b"));
        assert!(out.is_empty());
    }

    #[test]
    fn with_no_terminal_it_is_a_usage_error_with_no_call_and_no_read() {
        let calls = std::cell::Cell::new(0);
        let rpc = |_: &str, _: &Value| -> Result<Value, Failure> {
            calls.set(calls.get() + 1);
            Ok(list())
        };
        let mut out = Vec::new(); // no-mut: the picker would write here
        let open = || Some(Fake::new(vec![Ev::Bytes(b"\r")]));
        let got = selector_or_full(Pick::Stop, &words(&[]), &env(""), rpc, (&mut NoRead, &mut out), (false, open));
        let err = got.unwrap_err();
        assert!(err.is::<Usage>() && err.to_string().contains("LOBSTAH_TASK_ID"), "{err}");
        assert_eq!((calls.get(), out.is_empty()), (0, true));
    }

    #[test]
    fn on_a_terminal_the_full_picker_picks_and_stdin_is_not_read() {
        let mut out = Vec::new(); // no-mut: the picker writes here
        let rpc = |_: &str, _: &Value| -> Result<Value, Failure> { Ok(list()) };
        let open = || Some(Fake::new(vec![Ev::Bytes(b"\r")]));
        let got = selector_or_full(Pick::Stop, &words(&[]), &env(""), rpc, (&mut NoRead, &mut out), (true, open));
        assert_eq!(got.unwrap().as_deref(), Some("t-a"));
    }

    #[test]
    fn a_cancel_is_none_and_an_empty_list_is_the_exact_error() {
        let (got, _) = pick_with(&[], &env(""), &list(), "");
        assert_eq!(got.unwrap(), None);
        let (got, out) = pick_with(&[], &env(""), &json!({"tasks": []}), "");
        assert_eq!(
            got.unwrap_err().to_string(),
            "there are no open tasks. Run `lobstah` in a project directory to start one"
        );
        assert!(out.is_empty());
    }
}
