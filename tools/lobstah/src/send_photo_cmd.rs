//! `lobstah send-photo <path> [caption]` (SPEC 79.3): send one image to the Telegram topic of this task.

use std::error::Error;
use std::io::Write;
use std::time::Duration;

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;
use lobstah_telegram::photo_rules::{base_name, is_absolute};

use crate::current;
use crate::output;

type Failure = Box<dyn Error>;

/// The daemon upload takes up to 35 s after the file read, so the default 30 s socket wait is too short.
const WAIT: Duration = Duration::from_secs(60);

/// Rule 2.
const OUTSIDE: &str = "lobstah send-photo only works inside a Lobstah-managed terminal, where LOBSTAH_TASK_ID identifies the task to send to";
/// Rule 3.
const USAGE: &str = "usage: lobstah send-photo <path> [caption]";

/// The arguments of `send-photo`: the path, then the caption words.
#[derive(Args, Debug)]
pub struct PhotoArgs {
    /// The image path, then the caption
    #[arg(num_args = 0.., allow_hyphen_values = true, value_name = "path [caption]")]
    words: Vec<String>,
}

/// The absolute path and the caption. Rules 3, 4 and 5. A relative path joins the working directory.
fn plan(words: &[String], cwd: &str) -> Result<(String, String), Failure> {
    let Some(first) = words.first() else { return Err(USAGE.into()) };
    let path = if is_absolute(first) { first.clone() } else { format!("{}/{first}", cwd.trim_end_matches('/')) };
    Ok((path, words[1..].join(" ")))
}

/// Runs `lobstah send-photo`.
///
/// # Errors
///
/// Fails with the rule 2 text outside a managed terminal, the usage line without arguments, and the daemon error.
pub fn run(args: &PhotoArgs, env: &HookEnv, out: &mut impl Write) -> Result<(), Failure> {
    if env.task_id.is_empty() {
        return Err(OUTSIDE.into());
    }
    let cwd = std::env::current_dir()?;
    let (path, caption) = plan(&args.words, &cwd.to_string_lossy())?;
    let task = current::current_task(env)?;
    let mut params: Value = json!({"selector": task, "path": path}); // no-mut: the caption is added below
    if !caption.is_empty() {
        params["caption"] = json!(caption);
    }
    current::call_timeout(env, "task.send_photo", &params, WAIT)?;
    Ok(output::line(out, &format!("Sent {} to Telegram", base_name(&path)))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn no_words_is_the_usage_line() {
        assert_eq!(plan(&[], "/w").unwrap_err().to_string(), USAGE);
    }

    #[test]
    fn a_relative_path_joins_the_working_directory() {
        assert_eq!(plan(&words(&["a.png"]), "/w/").unwrap(), ("/w/a.png".to_owned(), String::new()));
        assert_eq!(plan(&words(&["/x/a.png"]), "/w").unwrap().0, "/x/a.png");
    }

    #[test]
    fn the_rest_joins_with_single_spaces() {
        assert_eq!(plan(&words(&["a.png", "one", "two"]), "/w").unwrap().1, "one two");
    }

    #[test]
    fn outside_a_terminal_it_fails_with_the_rule_2_text() {
        let env = HookEnv::default();
        let e = run(&PhotoArgs { words: words(&["a.png"]) }, &env, &mut Vec::new()).unwrap_err();
        assert_eq!(e.to_string(), OUTSIDE);
    }
}
