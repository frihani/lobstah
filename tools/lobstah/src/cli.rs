//! Command line surface. Holds no state. Talks to the daemon for task commands.

mod dispatch;
mod leading;
mod support;
#[cfg(test)]
mod tests;

use std::error::Error;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};

use crate::bet_cmd::BetWords;
use crate::current::Lifecycle;
use crate::daemon_cmd::DaemonArgs;
use crate::delete_cmd::DeleteArgs;
use crate::esc_cmd::EscArgs;
use crate::find_cmd::FindArgs;
use crate::keep_cmd::KeepArgs;
use crate::lead_cmd::LeadArgs;
use crate::learn_cmd::LearnArgs;
use crate::maintain_cmd::MaintainCli;
use crate::new_task::Terminal;
use crate::output;
use crate::purge_cmd::PurgeArgs;
use crate::remind_cmd::{RemindArgs, RemindersArgs, UnremindArgs};
use crate::run_cmd::{RunArgs, Usage};
use crate::send_photo_cmd::PhotoArgs;
use crate::stop_cmd::StopArgs;
use crate::sync_cmd::SyncArgs;
use lobstah_claude::hooks::HookEnv;

pub(crate) use dispatch::call;
pub(crate) use support::{Verb, attach_and_hint, attach_check, finish, finish_lines};

#[derive(Parser)]
#[command(name = "lobstah", version, about = "Run Claude Code tasks. With no command, show this help")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon in the foreground, or start it in the background with `--detached`
    Daemon(DaemonArgs),
    /// Restart the daemon into the installed build. Running sessions are not touched
    Restart,
    /// Print the version
    Version,
    /// Start a task in this directory and attach. Claude arguments go after `--`
    New {
        /// Create the task and print it, but do not attach
        #[arg(long)]
        no_attach: bool,
        /// Use this directory instead of the current one
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Print the task as JSON
        #[arg(long)]
        json: bool,
        /// Adopt this existing Claude session id instead of starting a new conversation
        #[arg(long, value_name = "ID")]
        resume: Option<String>,
        /// Arguments for Claude, such as `--model opus`
        #[arg(last = true)]
        claude: Vec<String>,
    },
    /// Start a task with the lead agent and a queued first prompt. Needs a lead.md agent file
    Lead(LeadArgs),
    /// List tasks
    List {
        /// Print JSON
        #[arg(long)]
        json: bool,
        /// Include done and archived tasks
        #[arg(long)]
        all: bool,
        /// List done and archived tasks only. `--all` wins when both are set
        #[arg(long)]
        done: bool,
    },
    /// Mark a task done and stop its session
    Done(Lifecycle),
    /// Move a done or archived task back to open
    Reopen {
        /// Task id, short id, slug or part of the title
        #[arg(num_args = 1..)]
        task: Vec<String>,
    },
    /// Archive a task and stop its session
    Archive(Lifecycle),
    /// Run Claude in this terminal and tell the daemon how it ended. The daemon starts it in each session
    Runtime {
        #[arg(long)]
        task_id: String,
        #[arg(long)]
        runtime_id: String,
        /// The Claude program and its arguments
        #[arg(last = true, required = true)]
        claude: Vec<String>,
    },
    /// Send a Claude hook event from stdin to the daemon. Always exits 0
    Hook,
    /// Attach this terminal to a task's session. Reopens a done task and resumes Claude when the session is gone
    Attach {
        /// Task id, short id, slug or part of the title. Omit it to pick one
        #[arg(num_args = 0..)]
        task: Vec<String>,
        /// Accepted for older scripts. Attach always reopens a done or archived task
        #[arg(long, hide = true)]
        reopen: bool,
    },
    /// Show interrupted work and recover it or leave it paused
    Recover {
        /// Task id, short id, slug or part of the title. Omit it to list interrupted tasks. Several tasks and --yes need a name
        task: Vec<String>,
        /// Recover without asking. Needed when stdin or stdout is not a terminal
        #[arg(long)]
        yes: bool,
    },
    /// Copy tasks and history once from the database of the earlier Go version. Run it with no daemon
    Import {
        /// The database file of the Go version (lobstah.db)
        #[arg(long)]
        from: PathBuf,
        /// Report what would be copied and write nothing
        #[arg(long)]
        dry_run: bool,
        /// Skip a task that cannot be imported instead of stopping
        #[arg(long)]
        skip_invalid: bool,
        /// Leave out the Telegram topics and the update offset
        #[arg(long)]
        no_chat: bool,
    },
    /// Install the daemon as a launchd agent (macOS) or a systemd user unit (Linux)
    Setup {
        /// Service label (macOS) or unit name (Linux). Default from `LOBSTAH_SERVICE_LABEL`
        #[arg(long)]
        label: Option<String>,
        /// Show the file and the commands and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Unload the job and remove its file
        #[arg(long)]
        remove: bool,
        /// Never prompt, so Telegram setup is skipped
        #[arg(long)]
        non_interactive: bool,
    },
    /// Check what Lobstah needs on this machine. Reads only. Exits 1 when a required check fails
    Doctor {
        /// Print one JSON array
        #[arg(long)]
        json: bool,
    },
    /// Type a command into a task's Claude pane as `! command`, or list the offered ones
    Run(RunArgs),
    /// Record one typed entry in the daily memory file of the agent workspace
    Learn(LearnArgs),
    /// Make the task folder and its task.md, and print the folder path
    Keep(KeepArgs),
    /// Send an image file to the Telegram topic of this task. Works inside a Lobstah terminal only
    SendPhoto(PhotoArgs),
    /// Stop the Claude session of a task and keep the task open. `attach` resumes it
    Stop(StopArgs),
    /// Delete a task for good: its database rows and its session. The folder is kept. Asks first
    Delete(DeleteArgs),
    /// Delete every empty initiated task: finished, never prompted. The folders are kept. Asks first
    Purge(PurgeArgs),
    /// Interrupt the current turn of a task with Ctrl-C. The session keeps running
    Esc(EscArgs),
    /// Match recorded task state to the live tmux sessions. `--dry-run` only reports
    Sync(SyncArgs),
    /// Search finished turns and task documents. `--limit N`, `--reindex`, `--json`
    Find(FindArgs),
    /// Record a reminder for a task: `--at <time>`, `--every <rule>`, `--keep-open`, then the prompt
    Remind(RemindArgs),
    /// List reminders. `--all` adds fired ones, `--json` prints JSON
    Reminders(RemindersArgs),
    /// Cancel a pending reminder by its short id or full id
    Unremind(UnremindArgs),
    /// Record a prediction: `--domain`, `--confidence`, `--by`, `--resolves`, `--task`, then the claim
    Bet(BetWords),
    /// Revise the confidence of an open prediction: `<id> --confidence <pct> <reason>`
    Update(BetWords),
    /// Record how a prediction turned out: `<id> --yes|--no [note]`
    Settle(BetWords),
    /// Take back a prediction that was never a real judgment: `<id> [reason]`
    Withdraw(BetWords),
    /// List predictions and the score. `--all` adds settled ones
    Bets(BetWords),
    /// Run the maintenance phases. `--dry-run`, `--phase <name>` (repeatable), `--stale-after <days>`, `--json`
    Maintain(MaintainCli),
    /// Rename a task
    Rename {
        /// Task id, short id, slug or part of the title
        task: String,
        /// New title
        #[arg(required = true, num_args = 1..)]
        title: Vec<String>,
    },
}

type Failure = Box<dyn Error>;

/// Runs the CLI with `args` (without the program name) and returns the exit code.
///
/// Normal output goes to `out`. Errors go to `err`. `hook_env` and `stdin` serve the `hook` command only.
/// An unknown command exits 2. Any other failure prints `lobstah: <message>` and exits 1.
pub fn run(
    args: &[String],
    hook_env: &HookEnv,
    stdin: &mut impl Read,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    run_in(args, hook_env, Terminal::NONE, stdin, out, err)
}

/// Like [`run`], with the terminal state given. A bare `lobstah` prints help.
pub fn run_in(
    args: &[String],
    hook_env: &HookEnv,
    term: Terminal,
    stdin: &mut impl Read,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    let args = &leading::rewrite(args);
    let argv = std::iter::once("lobstah".to_owned()).chain(args.iter().cloned());
    let cli = match Cli::try_parse_from(argv) {
        Ok(cli) => cli,
        Err(e) => return report_parse_error(&e, out, err),
    };
    let result =
        crate::daemon_start::ensure_for(args, term.is_interactive(), hook_env, err).and_then(|()| match &cli.command {
            None => output::text(out, &Cli::command().render_help().to_string())
                .map(|()| ExitCode::SUCCESS)
                .map_err(Into::into),
            Some(command) => dispatch::execute(command, hook_env, term, stdin, out),
        });
    match result {
        Ok(code) => code,
        Err(e) => {
            let _ = output::line(err, &format!("lobstah: {e}"));
            if e.is::<Usage>() { ExitCode::from(2) } else { ExitCode::FAILURE }
        }
    }
}

fn report_parse_error(e: &clap::Error, out: &mut impl Write, err: &mut impl Write) -> ExitCode {
    let rendered = e.render().to_string();
    let (code, sent) = match e.kind() {
        ErrorKind::DisplayVersion => (ExitCode::SUCCESS, output::line(out, &crate::version_text::text())),
        ErrorKind::DisplayHelp => (ExitCode::SUCCESS, output::text(out, &rendered)),
        kind => {
            let first = rendered.lines().next().unwrap_or_default();
            let message = first.strip_prefix("error: ").unwrap_or(first);
            let code = if matches!(kind, ErrorKind::InvalidSubcommand | ErrorKind::UnknownArgument) { 2 } else { 1 };
            (ExitCode::from(code), output::line(err, &format!("lobstah: {message}")))
        }
    };
    if sent.is_err() { ExitCode::FAILURE } else { code }
}
