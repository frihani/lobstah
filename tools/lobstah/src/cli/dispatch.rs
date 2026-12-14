//! Runs a parsed command: one match arm per command.

use std::io::{IsTerminal, Read, Write};
use std::process::ExitCode;

use serde_json::{Value, json};

use super::{Command, Failure, Verb, exec_attach};
use crate::bet_cmd;
use crate::current;
use crate::daemon::{self, DaemonError};
use crate::delete_cmd;
use crate::doctor;
use crate::esc_cmd;
use crate::find_cmd;
use crate::importer;
use crate::keep_cmd;
use crate::lead_cmd;
use crate::learn_cmd;
use crate::maintain_cmd;
use crate::new_task::{self, Attach, Request, Terminal};
use crate::output;
use crate::paths::Dirs;
use crate::purge_cmd;
use crate::recover::{self, Outcome};
use crate::remind_cmd;
use crate::run_cmd;
use crate::send_photo_cmd;
use crate::setup_run;
use crate::stop_cmd;
use crate::sync_cmd;
use lobstah_claude::hooks::HookEnv;
use lobstah_claude::runtime::{self, Launch};
use lobstah_rpc as rpc;

pub(super) fn execute(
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
        Command::Done(args) => current::run(Verb::Done, args, hook_env, term.stdin, (stdin, out))?,
        Command::Reopen { task } => current::reopen(task, hook_env, term.stdin, (stdin, out))?,
        Command::Archive(args) => current::run(Verb::Archive, args, hook_env, term.stdin, (stdin, out))?,
        Command::Runtime { task_id, runtime_id, claude } => {
            let launch = Launch { task_id: task_id.clone(), runtime_id: runtime_id.clone(), argv: claude.clone() };
            return Ok(runtime::run(hook_env, &launch));
        }
        Command::Hook => {
            let default_socket = || resolve_dirs().ok().and_then(|dirs| dirs.socket().ok());
            return Ok(crate::hook_permission::run(hook_env, default_socket, stdin, out));
        }
        Command::Attach { task, reopen } => return crate::picker::attach::run(task, *reopen, term, (stdin, out)),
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
        Command::Stop(args) => stop_cmd::run(args, hook_env, term.stdin, (stdin, out))?,
        Command::Delete(args) => {
            delete_cmd::run_picking(call, stdin, out, args, delete_cmd::terminal(), &crate::timefmt::now_rfc3339())?;
        }
        Command::Purge(args) => {
            purge_cmd::run(call, stdin, out, args, delete_cmd::terminal(), &crate::timefmt::now_rfc3339())?;
        }
        Command::Esc(args) => esc_cmd::run(args, hook_env, term.stdin, (stdin, out))?,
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

pub(super) fn resolve_dirs() -> Result<Dirs, Failure> {
    Ok(Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir())?)
}

pub(crate) fn call(method: &str, params: &Value) -> Result<Value, Failure> {
    let socket = resolve_dirs()?.socket()?;
    Ok(rpc::call(&socket, method, params)?)
}

pub(super) fn print_tasks(out: &mut impl Write, tasks: &Value, as_json: bool) -> Result<(), Failure> {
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
