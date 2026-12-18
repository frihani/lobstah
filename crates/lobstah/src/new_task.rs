//! `lobstah new`: create a task in a directory, then attach this terminal to it.

use std::error::Error;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;
use lobstah_rpc as rpc;
use lobstah_tasks::{flag_name, owned_advice, owned_flag};

use crate::cli::{attach_and_hint, call};
use crate::output;

type Failure = Box<dyn Error>;

/// Which of the standard streams are terminals. `main` reads it once. Tests pass their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Terminal {
    pub stdin: bool,
    pub stdout: bool,
}

impl Terminal {
    /// No terminal. Output is a pipe or a file.
    pub const NONE: Self = Self { stdin: false, stdout: false };

    /// Reads the real streams of this process.
    #[must_use]
    pub fn detect() -> Self {
        Self { stdin: std::io::stdin().is_terminal(), stdout: std::io::stdout().is_terminal() }
    }

    /// True when both streams are terminals, which tmux needs to attach.
    #[must_use]
    pub fn is_interactive(self) -> bool {
        self.stdin && self.stdout
    }
}

/// Whether to attach after the task exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attach {
    Auto,
    Skip,
}

impl Attach {
    #[must_use]
    pub fn from_flag(no_attach: bool) -> Self {
        if no_attach { Self::Skip } else { Self::Auto }
    }
}

/// What the user asked for.
pub struct Request<'a> {
    pub cwd: Option<&'a Path>,
    pub claude: &'a [String],
    pub attach: Attach,
    pub json: bool,
    /// The Claude session id for the task to adopt (`--resume`).
    pub adopt: Option<&'a str>,
}

impl<'a> Request<'a> {
    /// The request that a bare `lobstah` makes.
    #[must_use]
    pub fn bare() -> Self {
        Self { cwd: None, claude: &[], attach: Attach::Auto, json: false, adopt: None }
    }
}

/// True when the command should attach: asked for and both streams are terminals.
#[must_use]
pub fn should_attach(attach: Attach, term: Terminal) -> bool {
    attach == Attach::Auto && term.is_interactive()
}

/// Refuses a run inside a managed session. Every Lobstah tmux session sets these two variables.
fn check_not_nested(env: &HookEnv) -> Result<(), Failure> {
    if env.task_id.is_empty() && env.runtime_id.is_empty() {
        Ok(())
    } else {
        Err("nested sessions are not allowed: this terminal already runs inside a Lobstah task".into())
    }
}

/// Refuses a Claude argument that Lobstah owns.
fn check_claude(args: &[String]) -> Result<(), Failure> {
    match owned_flag(args) {
        None => Ok(()),
        Some(arg) => Err(format!(
            "`{}` is set by Lobstah and cannot be passed. {}",
            flag_name(arg),
            owned_advice(arg).unwrap_or("Run `claude` directly for an unmanaged session")
        )
        .into()),
    }
}

/// The directory for the task. `--cwd` is resolved and must be a directory. Else the current one.
fn resolve_cwd(requested: Option<&Path>) -> Result<String, Failure> {
    let dir = match requested {
        Some(path) => {
            std::fs::canonicalize(path).map_err(|e| format!("--cwd {} is not usable: {e}", path.display())).and_then(
                |p| if p.is_dir() { Ok(p) } else { Err(format!("--cwd {} is not a directory", path.display())) },
            )?
        }
        None => std::env::current_dir().map_err(|e| format!("cannot read the current directory: {e}"))?,
    };
    dir.to_str().map(str::to_owned).ok_or_else(|| "the directory path is not valid text".into())
}

/// Turns a socket failure into the one line that says what to do.
fn explain(e: Failure) -> Failure {
    match e.downcast_ref::<rpc::CallError>() {
        Some(rpc::CallError::Connect { .. }) => "the daemon is not running. Run `lobstah setup` to install it".into(),
        _ => e,
    }
}

/// The one line printed for a new task.
fn created_line(task: &Value) -> String {
    let field = |k: &str| task[k].as_str().unwrap_or("");
    format!("{}  {}", field("short_id"), field("title"))
}

/// Creates the task, prints it, and attaches when asked and possible. It returns only when nothing was attached.
pub fn run(env: &HookEnv, req: &Request<'_>, term: Terminal, out: &mut impl Write) -> Result<ExitCode, Failure> {
    run_with_prompt(env, req, "", term, out)
}

/// The `task.create` params. `initial_prompt` is set only for a prompt that is not blank.
fn create_params(cwd: &str, claude: &[String], prompt: &str) -> Value {
    let mut params = json!({"origin": "desktop", "cwd": cwd, "launch_args": claude}); // no-mut: the prompt is added when set
    if !prompt.trim().is_empty() {
        params["initial_prompt"] = json!(prompt);
    }
    params
}

/// As `run`, with a first prompt that the daemon queues. A blank prompt sends none.
pub fn run_with_prompt(
    env: &HookEnv,
    req: &Request<'_>,
    prompt: &str,
    term: Terminal,
    out: &mut impl Write,
) -> Result<ExitCode, Failure> {
    check_not_nested(env)?;
    check_claude(req.claude)?;
    if let Some(id) = req.adopt {
        crate::new_adopt::check(id)?;
    }
    let cwd = resolve_cwd(req.cwd)?;
    let params = crate::new_adopt::with_adopt(create_params(&cwd, req.claude, prompt), req.adopt);
    let made = call("task.create", &params).map_err(explain)?;
    let id = made["task_id"].as_str().unwrap_or_default();
    let got = call("task.get", &json!({"selector": id}))
        .map_err(|e| format!("the task {id} was created, but reading it failed: {e}. Run `lobstah attach {id}`"))?;
    let task = &got["task"];
    output::line(out, &if req.json { task.to_string() } else { created_line(task) })?;
    if let Some(session) = req.adopt {
        let short = task["short_id"].as_str().unwrap_or_default();
        output::line(&mut std::io::stderr(), &crate::new_adopt::line(short, session))?;
    }
    if should_attach(req.attach, term) {
        return attach_and_hint(&made, out);
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::sink::Sink;
    use crate::testdir::TestDir;

    /// Runs the CLI. Every case here fails before any call to the daemon.
    fn run_cli(args: &[&str], env: &HookEnv, term: Terminal) -> (ExitCode, String, String) {
        let (out, err) = (Sink::default(), Sink::default());
        let code = crate::cli::run_in(&strings(args), env, term, &mut std::io::empty(), &mut &out, &mut &err);
        (code, out.text(), err.text())
    }

    fn nested() -> HookEnv {
        HookEnv { task_id: "t".to_owned(), ..HookEnv::default() }
    }

    #[test]
    fn new_refuses_an_owned_flag_and_a_nested_run_before_any_call() {
        let (code, out, err) = run_cli(&["new", "--", "--resume", "x"], &HookEnv::default(), Terminal::NONE);
        assert_eq!((code, out.as_str()), (ExitCode::FAILURE, ""));
        assert!(err.starts_with("lobstah: `--resume` is set by Lobstah"), "{err}");
        let (code, out, err) = run_cli(&["new", "--no-attach"], &nested(), Terminal::NONE);
        assert_eq!((code, out.as_str()), (ExitCode::FAILURE, ""));
        assert!(err.contains("nested sessions are not allowed"), "{err}");
    }

    #[test]
    fn a_bare_command_prints_help_and_starts_no_task_on_any_terminal() {
        for term in [
            Terminal::NONE,
            Terminal { stdin: true, stdout: true },
            Terminal { stdin: true, stdout: false },
            Terminal { stdin: false, stdout: true },
        ] {
            let (code, out, err) = run_cli(&[], &nested(), term);
            assert_eq!((code, err.as_str()), (ExitCode::SUCCESS, ""));
            assert!(out.contains("Usage:"), "{out}");
        }
    }

    #[test]
    fn the_help_for_new_is_short_and_lists_its_flags() {
        let (code, out, _) = run_cli(&["help", "new"], &HookEnv::default(), Terminal::NONE);
        assert_eq!(code, ExitCode::SUCCESS);
        for want in ["--no-attach", "--cwd", "--json", "--"] {
            assert!(out.contains(want), "{want}: {out}");
        }
        assert!(out.lines().count() < 20, "{out}");
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn attach_needs_the_flag_and_two_terminals() {
        let both = Terminal { stdin: true, stdout: true };
        assert!(should_attach(Attach::Auto, both));
        assert!(!should_attach(Attach::Skip, both));
        assert!(!should_attach(Attach::Auto, Terminal { stdin: true, stdout: false }));
        assert!(!should_attach(Attach::Auto, Terminal { stdin: false, stdout: true }));
        assert!(!should_attach(Attach::Auto, Terminal::NONE));
        assert_eq!(Attach::from_flag(true), Attach::Skip);
        assert_eq!(Attach::from_flag(false), Attach::Auto);
    }

    #[test]
    fn a_managed_session_is_refused() {
        assert!(check_not_nested(&HookEnv::default()).is_ok());
        for env in [
            HookEnv { task_id: "t".to_owned(), ..HookEnv::default() },
            HookEnv { runtime_id: "r".to_owned(), ..HookEnv::default() },
        ] {
            let msg = check_not_nested(&env).unwrap_err().to_string();
            assert!(msg.contains("nested sessions are not allowed"), "{msg}");
        }
    }

    #[test]
    fn owned_flags_are_refused_by_name() {
        assert!(check_claude(&strings(&["--model", "opus", "--effort=low"])).is_ok());
        let msg = check_claude(&strings(&["--resume=abc"])).unwrap_err().to_string();
        assert!(msg.starts_with("`--resume` is set by Lobstah"), "{msg}");
        assert!(check_claude(&strings(&["-p", "hi"])).is_err());
        let msg = check_claude(&strings(&["--worktree=x"])).unwrap_err().to_string();
        assert!(msg.contains("lobstah new --cwd <dir>"), "{msg}");
    }

    #[test]
    fn cwd_must_be_an_existing_directory_and_is_resolved() {
        let dir = TestDir::new();
        let sub = dir.0.join("a");
        std::fs::create_dir(&sub).unwrap();
        let want = std::fs::canonicalize(&sub).unwrap();
        assert_eq!(resolve_cwd(Some(&sub.join("..").join("a"))).unwrap(), want.to_str().unwrap());
        let file = dir.0.join("f");
        std::fs::write(&file, "x").unwrap();
        assert!(resolve_cwd(Some(&file)).unwrap_err().to_string().contains("not a directory"));
        assert!(resolve_cwd(Some(&dir.0.join("missing"))).unwrap_err().to_string().contains("not usable"));
        assert!(resolve_cwd(None).unwrap().starts_with('/'));
    }

    #[test]
    fn the_create_params_carry_a_prompt_only_when_it_is_not_blank() {
        let args = strings(&["--model", "x"]);
        let plain = json!({"origin": "desktop", "cwd": "/w", "launch_args": ["--model", "x"]});
        assert_eq!(create_params("/w", &args, ""), plain);
        assert_eq!(create_params("/w", &args, " \n"), plain);
        let with = create_params("/w", &args, "do x");
        assert_eq!(with["initial_prompt"], "do x");
        assert_eq!(with["launch_args"], plain["launch_args"]);
    }

    #[test]
    fn the_line_has_the_short_id_and_the_title() {
        assert_eq!(created_line(&json!({"short_id": "ab12cd", "title": "proj"})), "ab12cd  proj");
    }

    #[test]
    fn a_missing_daemon_names_setup() {
        let err = rpc::CallError::Connect { path: "/x".into(), source: std::io::Error::other("no") };
        assert!(explain(Box::new(err)).to_string().contains("`lobstah setup`"));
        assert_eq!(explain("other".into()).to_string(), "other");
    }
}
