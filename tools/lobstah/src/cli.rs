//! Command line surface. Holds no state. Talks to the daemon for task commands.

use std::error::Error;
use std::io::{IsTerminal, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};
use serde_json::{Value, json};

use lobstah_core::ids::SessionName;

use crate::bet_cmd::{self, BetWords};
use crate::current::{self, Lifecycle};
use crate::daemon::{self, DaemonError, Settings};
use crate::delete_cmd::{self, DeleteArgs};
use crate::doctor;
use crate::esc_cmd::{self, EscArgs};
use crate::find_cmd::{self, FindArgs};
use crate::importer;
use crate::keep_cmd::{self, KeepArgs};
use crate::lead_cmd::{self, LeadArgs};
use crate::learn_cmd::{self, LearnArgs};
use crate::maintain_cmd::{self, MaintainArgs};
use crate::new_task::{self, Attach, Request, Terminal};
use crate::output;
use crate::paths::Dirs;
use crate::purge_cmd::{self, PurgeArgs};
use crate::recover::{self, Outcome};
use crate::remind_cmd::{self, RemindArgs, RemindersArgs, UnremindArgs};
use crate::run_cmd::{self, RunArgs, Usage};
use crate::send_photo_cmd::{self, PhotoArgs};
use crate::setup_run;
use crate::stop_cmd::{self, StopArgs};
use crate::sync_cmd::{self, SyncArgs};
use lobstah_claude::hooks::HookEnv;
use lobstah_claude::runtime::{self, Launch};
use lobstah_rpc as rpc;

#[derive(Parser)]
#[command(name = "lobstah", version, about = "Run Claude Code tasks. With no command, start one here")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon in the foreground
    Daemon {
        /// Exit 0 when a daemon already runs; else run in the foreground. Does not detach yet: start the daemon from a service manager or tmux
        #[arg(long)]
        detached: bool,
    },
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
        /// Arguments for Claude, such as `--model opus`
        #[arg(last = true)]
        claude: Vec<String>,
    },
    /// Start a task led by Fable with a queued first prompt. Needs a lead.md agent file
    Lead(LeadArgs),
    /// List tasks
    List {
        /// Print JSON
        #[arg(long)]
        json: bool,
        /// Include done and archived tasks
        #[arg(long)]
        all: bool,
    },
    /// Mark a task done and stop its session
    Done(Lifecycle),
    /// Move a done or archived task back to open
    Reopen {
        /// Task id, short id, slug or part of the title
        #[arg(required = true, num_args = 1..)]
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
    /// Attach this terminal to a task's session. Resumes Claude when the session is gone
    Attach {
        /// Task id, short id, slug or part of the title
        #[arg(required = true, num_args = 1..)]
        task: Vec<String>,
        /// Reopen a done or archived task first
        #[arg(long)]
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
    /// Copy tasks and history once from an original lobstah database. Run it with no daemon
    Import {
        /// The original database file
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
    /// Run the maintenance phases. Only `reminders` is built. `--dry-run`, `--phase <name>`, `--json`
    Maintain(MaintainArgs),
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

/// Like [`run`], with the terminal state given. A bare `lobstah` starts a task only on a terminal.
pub fn run_in(
    args: &[String],
    hook_env: &HookEnv,
    term: Terminal,
    stdin: &mut impl Read,
    out: &mut impl Write,
    err: &mut impl Write,
) -> ExitCode {
    let argv = std::iter::once("lobstah".to_owned()).chain(args.iter().cloned());
    let cli = match Cli::try_parse_from(argv) {
        Ok(cli) => cli,
        Err(e) => return report_parse_error(&e, out, err),
    };
    let result = match &cli.command {
        None if term.is_interactive() => new_task::run(hook_env, &Request::bare(), term, out),
        None => {
            output::text(out, &Cli::command().render_help().to_string()).map(|()| ExitCode::SUCCESS).map_err(Into::into)
        }
        Some(command) => execute(command, hook_env, term, stdin, out),
    };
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
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => (ExitCode::SUCCESS, output::text(out, &rendered)),
        kind => {
            let first = rendered.lines().next().unwrap_or_default();
            let message = first.strip_prefix("error: ").unwrap_or(first);
            let code = if matches!(kind, ErrorKind::InvalidSubcommand | ErrorKind::UnknownArgument) { 2 } else { 1 };
            (ExitCode::from(code), output::line(err, &format!("lobstah: {message}")))
        }
    };
    if sent.is_err() { ExitCode::FAILURE } else { code }
}

fn execute(
    command: &Command,
    hook_env: &HookEnv,
    term: Terminal,
    stdin: &mut impl Read,
    out: &mut impl Write,
) -> Result<ExitCode, Failure> {
    match command {
        Command::Version => output::line(out, &format!("lobstah {}", env!("CARGO_PKG_VERSION")))?,
        Command::Daemon { detached } => {
            let exe = hook_env.exe.as_deref().ok_or("cannot resolve the path of this program")?;
            return match daemon::run(&resolve_dirs()?, exe) {
                Err(DaemonError::AlreadyRunning) if *detached => Ok(ExitCode::SUCCESS),
                Err(e) => Err(e.into()),
                Ok(()) => Ok(ExitCode::SUCCESS),
            };
        }
        Command::New { no_attach, cwd, json, claude } => {
            let req = Request { cwd: cwd.as_deref(), claude, attach: Attach::from_flag(*no_attach), json: *json };
            return new_task::run(hook_env, &req, term, out);
        }
        Command::Lead(args) => return lead_cmd::run(args, hook_env, term, out),
        Command::List { json, all } => {
            let result = call("task.list", &json!({"all": all}))?;
            print_tasks(out, &result["tasks"], *json)?;
        }
        Command::Done(args) => current::run(Verb::Done, args, hook_env, stdin, out)?,
        Command::Reopen { task } => finish(out, Verb::Reopen, &task.join(" "), false)?,
        Command::Archive(args) => current::run(Verb::Archive, args, hook_env, stdin, out)?,
        Command::Runtime { task_id, runtime_id, claude } => {
            let launch = Launch { task_id: task_id.clone(), runtime_id: runtime_id.clone(), argv: claude.clone() };
            return Ok(runtime::run(hook_env, &launch));
        }
        Command::Hook => {
            let default_socket = || resolve_dirs().ok().and_then(|dirs| dirs.socket().ok());
            return Ok(crate::hook_permission::run(hook_env, default_socket, stdin, out));
        }
        Command::Attach { task, reopen } => {
            attach_check(std::io::stdin().is_terminal())?;
            let result = call("task.attach", &json!({"selector": task.join(" "), "reopen": reopen}))?;
            return Err(exec_attach(&result));
        }
        Command::Recover { task, yes } => {
            let terminal = if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
                recover::Terminal::Yes
            } else {
                recover::Terminal::No
            };
            let outcome = recover::run(call, stdin, out, &task.join(" "), *yes, terminal)?;
            if let Outcome::Attach(result) = outcome {
                if std::io::stdin().is_terminal() {
                    return Err(exec_attach(&result));
                }
                let id = result["task_id"].as_str().unwrap_or_default();
                output::line(out, &format!("Run `lobstah attach {id}` to join the session."))?;
            }
        }
        Command::Import { from, dry_run, skip_invalid, no_chat } => {
            let (mode, invalid, chat) =
                (importer::mode(*dry_run), importer::on_invalid(*skip_invalid), importer::chat(*no_chat));
            importer::run(out, &resolve_dirs()?, from, mode, invalid, chat)?;
        }
        Command::Setup { label, dry_run, remove, non_interactive } => {
            let (action, mode) = (setup_run::action(*remove), setup_run::mode(*dry_run));
            setup_run::command(out, hook_env.exe.as_deref(), label.as_deref(), action, mode, *non_interactive, stdin)?;
        }
        Command::Doctor { json } => {
            return Ok(doctor::run(out, hook_env.exe.as_deref(), doctor::Format::from_flag(*json))?);
        }
        Command::Run(args) => run_cmd::run(args, hook_env, stdin, out, &mut std::io::stderr())?,
        Command::Keep(args) => keep_cmd::run(args, hook_env, out)?,
        Command::Learn(args) => learn_cmd::run(args, out)?,
        Command::SendPhoto(args) => send_photo_cmd::run(args, hook_env, out)?,
        Command::Stop(args) => stop_cmd::run(args, hook_env, out)?,
        Command::Delete(args) => {
            delete_cmd::run(call, stdin, out, args, delete_cmd::terminal(), &crate::timefmt::now_rfc3339())?;
        }
        Command::Purge(args) => {
            purge_cmd::run(call, stdin, out, args, delete_cmd::terminal(), &crate::timefmt::now_rfc3339())?;
        }
        Command::Esc(args) => esc_cmd::run(args, hook_env, out)?,
        Command::Sync(args) => sync_cmd::run(args, hook_env, out)?,
        Command::Find(args) => find_cmd::run(args, hook_env, out, &mut std::io::stderr())?,
        Command::Maintain(args) => maintain_cmd::run(args, hook_env, out)?,
        Command::Remind(args) => remind_cmd::run_remind(args, hook_env, out)?,
        Command::Reminders(args) => remind_cmd::run_list(args, hook_env, out)?,
        Command::Unremind(args) => remind_cmd::run_unremind(args, hook_env, out)?,
        Command::Bet(args) => bet_cmd::run_bet(args, hook_env, out)?,
        Command::Update(args) => bet_cmd::run_update(args, hook_env, out)?,
        Command::Settle(args) => bet_cmd::run_settle(args, hook_env, out)?,
        Command::Withdraw(args) => bet_cmd::run_withdraw(args, hook_env, out)?,
        Command::Bets(args) => bet_cmd::run_bets(args, hook_env, out)?,
        Command::Rename { task, title } => {
            let done = call("task.rename", &json!({"selector": task, "title": title.join(" ")}))?;
            output::line(out, &format!("Renamed: {}", done["title"].as_str().unwrap_or("")))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Replaces this process with `tmux attach` to the session in `result`. It returns only on failure.
pub(crate) fn exec_attach(result: &Value) -> Failure {
    let name = match SessionName::parse(result["tmux_session"].as_str().unwrap_or_default()) {
        Ok(name) => name,
        Err(e) => return e.into(),
    };
    let socket = Settings::resolve(|n| std::env::var(n).ok()).tmux_socket;
    match attach_args(&socket, &name) {
        Some(args) => std::process::Command::new("tmux").args(args).exec().into(),
        None => "the tmux socket is not usable".into(),
    }
}

/// Attach needs a terminal, so it never hangs when input is a pipe.
fn attach_check(terminal: bool) -> Result<(), Failure> {
    if terminal { Ok(()) } else { Err("attach needs a terminal".into()) }
}

/// The tmux arguments that attach to one session by exact name. `None` when the socket has `#`.
fn attach_args(socket: &str, name: &SessionName) -> Option<Vec<String>> {
    if socket.is_empty() || socket.contains('#') {
        return None;
    }
    Some(["-L", socket, "attach-session", "-t", &format!("={name}")].iter().map(|s| (*s).to_owned()).collect())
}

#[derive(Clone, Copy)]
pub(crate) enum Verb {
    Done,
    Reopen,
    Archive,
}

pub(crate) fn finish(out: &mut impl Write, verb: Verb, selector: &str, force: bool) -> Result<(), Failure> {
    let method = match verb {
        Verb::Done => "task.complete",
        Verb::Reopen => "task.reopen",
        Verb::Archive => "task.archive",
    };
    let result = call(method, &json!({"selector": selector, "force": force}))?;
    for line in finish_lines(verb, &result) {
        output::line(out, &line)?;
    }
    Ok(())
}

/// The lines printed after a lifecycle action. A repeat prints one line.
pub(crate) fn finish_lines(verb: Verb, result: &Value) -> Vec<String> {
    let title = result["title"].as_str().unwrap_or("");
    let (repeat_key, repeat_word) = match verb {
        Verb::Done => ("already_done", "done"),
        Verb::Reopen => ("already_open", "open"),
        Verb::Archive => ("already_archived", "archived"),
    };
    if result[repeat_key].as_bool() == Some(true) {
        return vec![format!("{title} is already {repeat_word}.")];
    }
    match verb {
        Verb::Done => vec![format!("Done: {title}"), "  History is kept. `lobstah reopen` continues it.".to_owned()],
        Verb::Archive => {
            vec![format!("Archived: {title}"), "  History is kept. `lobstah reopen` continues it.".to_owned()]
        }
        Verb::Reopen => vec![format!("Reopened: {title}")],
    }
}

fn resolve_dirs() -> Result<Dirs, Failure> {
    Ok(Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir())?)
}

pub(crate) fn call(method: &str, params: &Value) -> Result<Value, Failure> {
    let socket = resolve_dirs()?.socket()?;
    Ok(rpc::call(&socket, method, params)?)
}

fn print_tasks(out: &mut impl Write, tasks: &Value, as_json: bool) -> Result<(), Failure> {
    let items = tasks.as_array().map_or(&[][..], Vec::as_slice);
    if as_json {
        output::line(out, &tasks.to_string())?;
    } else if items.is_empty() {
        output::line(out, "No tasks. Run `lobstah` in a project directory to start one.")?;
    } else {
        for task in items {
            let field = |k: &str| task[k].as_str().unwrap_or("").to_owned();
            let queued = task["pending_inputs"].as_u64().map_or(String::new(), |n| format!("  [{n} queued]"));
            output::line(out, &format!("{}  {}  {}{queued}", field("short_id"), field("lifecycle"), field("title")))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::sink::Sink;
    use std::io;

    fn run_with(args: &[&str]) -> (ExitCode, String, String) {
        let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let (out, err) = (Sink::default(), Sink::default());
        let code = run(&owned, &HookEnv::default(), &mut io::empty(), &mut &out, &mut &err);
        (code, out.text(), err.text())
    }

    fn run_hook(stdin: &str, socket: &std::path::Path) -> (ExitCode, String, String) {
        let hook_env = HookEnv { socket: Some(socket.to_path_buf()), ..HookEnv::default() };
        let (out, err) = (Sink::default(), Sink::default());
        let args = ["hook".to_owned()];
        let code = run(&args, &hook_env, &mut stdin.as_bytes(), &mut &out, &mut &err);
        (code, out.text(), err.text())
    }

    #[test]
    fn hook_exits_0_and_prints_nothing_on_bad_input_or_a_missing_daemon() {
        let dir = crate::testdir::TestDir::new();
        let socket = dir.0.join("none.sock");
        for stdin in ["", "garbage", r#"{"hook_event_name":"Stop"}"#] {
            let (code, out, err) = run_hook(stdin, &socket);
            assert_eq!((code, out.as_str(), err.as_str()), (ExitCode::SUCCESS, "", ""), "{stdin}");
        }
    }

    #[test]
    fn done_and_archive_take_force_and_hook_is_listed() {
        let (_, help, _) = run_with(&["help", "done"]);
        assert!(help.contains("--force"), "{help}");
        let (_, help, _) = run_with(&["help", "archive"]);
        assert!(help.contains("--force"), "{help}");
        assert!(run_with(&[]).1.contains("hook"));
    }

    #[test]
    fn version_flag_and_command_print_the_version() {
        let expected = format!("lobstah {}\n", env!("CARGO_PKG_VERSION"));
        for args in [&["--version"][..], &["-V"], &["version"]] {
            let (code, out, err) = run_with(args);
            assert_eq!(code, ExitCode::SUCCESS, "{args:?}");
            assert_eq!(out, expected, "{args:?}");
            assert!(err.is_empty());
        }
    }

    #[test]
    fn no_arguments_print_help_and_exit_0() {
        let (code, out, err) = run_with(&[]);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(out.contains("Usage:") && out.contains("rename"), "{out}");
        assert!(err.is_empty());
    }

    #[test]
    fn help_for_a_known_command_exits_0() {
        let (code, out, _) = run_with(&["help", "list"]);
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(out.contains("--json"), "{out}");
    }

    #[test]
    fn unknown_command_exits_2() {
        let (code, out, err) = run_with(&["frobnicate"]);
        assert_eq!(code, ExitCode::from(2));
        assert!(out.is_empty());
        assert!(err.starts_with("lobstah: "), "{err}");
    }

    #[test]
    fn help_for_an_unknown_command_exits_2() {
        assert_eq!(run_with(&["help", "frobnicate"]).0, ExitCode::from(2));
    }

    #[test]
    fn a_missing_argument_exits_1_with_a_prefixed_message() {
        let (code, out, err) = run_with(&["rename"]);
        assert_eq!(code, ExitCode::FAILURE);
        assert!(out.is_empty());
        assert!(err.starts_with("lobstah: "), "{err}");
        assert_eq!(run_with(&["rename", "abc"]).0, ExitCode::FAILURE);
    }

    #[test]
    fn an_unknown_flag_on_a_known_command_exits_2() {
        assert_eq!(run_with(&["list", "--bogus"]).0, ExitCode::from(2));
    }

    #[test]
    fn lifecycle_lines_match_the_original_output() {
        let r = json!({"title": "T", "short_id": "ab12cd"});
        assert_eq!(finish_lines(Verb::Done, &r), ["Done: T", "  History is kept. `lobstah reopen` continues it."]);
        assert_eq!(finish_lines(Verb::Archive, &r)[0], "Archived: T");
        assert_eq!(finish_lines(Verb::Reopen, &r), ["Reopened: T"]);
        assert_eq!(finish_lines(Verb::Done, &json!({"title": "T", "already_done": true})), ["T is already done."]);
        assert_eq!(
            finish_lines(Verb::Archive, &json!({"title": "T", "already_archived": true})),
            ["T is already archived."]
        );
        assert_eq!(finish_lines(Verb::Reopen, &json!({"title": "T", "already_open": true})), ["T is already open."]);
        assert_eq!(finish_lines(Verb::Done, &json!({"title": "T", "already_done": false}))[0], "Done: T");
    }

    #[test]
    fn lifecycle_commands_need_a_task() {
        for cmd in ["done", "reopen", "archive"] {
            let (code, out, err) = run_with(&[cmd]);
            assert_eq!((code, out.is_empty()), (ExitCode::FAILURE, true), "{cmd}");
            assert!(err.starts_with("lobstah: "), "{err}");
        }
    }

    #[test]
    fn a_session_name_with_tmux_target_syntax_is_refused_before_exec() {
        for bad in ["lb:1", "lb.1", "lb 1", "", "a#b", "=x"] {
            assert!(SessionName::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn attach_needs_a_terminal_and_builds_an_exact_tmux_vector() {
        assert_eq!(attach_check(false).unwrap_err().to_string(), "attach needs a terminal");
        assert!(attach_check(true).is_ok());
        let name = SessionName::parse("lb-000001-p").unwrap();
        assert_eq!(attach_args("sock", &name).unwrap(), ["-L", "sock", "attach-session", "-t", "=lb-000001-p"]);
        assert_eq!(attach_args("so#ck", &name), None);
        assert_eq!(attach_args("", &name), None);
        assert!(run_with(&["help", "attach"]).1.contains("--reopen"));
    }

    #[test]
    fn task_list_prints_the_empty_message_and_json() {
        let sink = Sink::default();
        print_tasks(&mut &sink, &json!([]), false).unwrap();
        assert_eq!(sink.text(), "No tasks. Run `lobstah` in a project directory to start one.\n");
        let sink = Sink::default();
        print_tasks(&mut &sink, &json!([]), true).unwrap();
        assert_eq!(sink.text(), "[]\n");
        let sink = Sink::default();
        print_tasks(&mut &sink, &json!([{"short_id": "ab12cd", "lifecycle": "OPEN", "title": "t"}]), false).unwrap();
        assert_eq!(sink.text(), "ab12cd  OPEN  t\n");
    }
}
