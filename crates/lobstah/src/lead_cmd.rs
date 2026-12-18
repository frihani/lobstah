//! `lobstah lead`: `lobstah new --agent lead` plus a queued first prompt.

use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;

use lobstah_claude::hooks::HookEnv;

use crate::new_task::{self, Attach, Request, Terminal};
use crate::paths::Dirs;
use crate::{folders, output};

type Failure = Box<dyn Error>;

const AGENT: &str = "lead";
const AGENT_FILE: &str = "lead.md";
const VALUE_FLAGS: [&str; 8] = [
    "--model",
    "--agent",
    "--effort",
    "--permission-mode",
    "--add-dir",
    "--fallback-model",
    "--mcp-config",
    "--plugin-dir",
];

const USAGE: &str = "lead: start a task whose planning session delegates to worker agents

usage: lobstah lead [claude flags] \"<prompt>\"

  Same as: lobstah new --agent lead
  Claude's own default model plans, unless tasks.lead_model in config.yaml names one.
  The prompt is queued as the first instruction, not stored as a launch argument.
  Needs a lead.md agent file in ~/.claude/agents or a .claude/agents folder above here.
  `lobstah setup` writes lead.md, worker.md and reviewer.md there when they are missing.
  A --model or --agent flag replaces the default. Use \"--\" before a prompt that starts with \"-\".
";

const MISSING: &str = "lead: no lead.md found in ~/.claude/agents or a .claude/agents folder above this directory. Run `lobstah setup` to add it, or start the task with `lobstah new`";

/// The arguments of `lead`. Claude flags and the prompt words, as typed.
#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct LeadArgs {
    /// Claude flags and the prompt. Use `--` before a prompt that starts with `-`
    #[arg(allow_hyphen_values = true, value_name = "ARGS")]
    args: Vec<String>,
    /// Prompt words after `--`. The parser removes the `--`, so `joined` puts it back
    #[arg(last = true, hide = true)]
    after: Vec<String>,
}

impl LeadArgs {
    /// The arguments as typed, with the `--` that the parser took out.
    fn joined(&self) -> Vec<String> {
        let dash = (!self.after.is_empty()).then(|| "--".to_owned());
        self.args.iter().cloned().chain(dash).chain(self.after.iter().cloned()).collect()
    }
}

/// The folders the agent file is searched in, and the planning model.
pub struct Where<'a> {
    pub home: Option<&'a Path>,
    pub cwd: &'a Path,
    pub model: Option<&'a str>,
}

/// True when `-h` or `--help` appears before any `--`.
fn wants_help(args: &[String]) -> bool {
    args.iter().take_while(|a| *a != "--").any(|a| a == "-h" || a == "--help")
}

/// Splits the arguments into Claude flags and the trimmed prompt.
fn split(args: &[String]) -> (Vec<String>, String) {
    let (mut flags, mut words) = (Vec::new(), Vec::new()); // no-mut: both grow in the loop
    // no-mut: the iterator advances inside the loop
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        if a == "--" {
            words.extend(rest.by_ref().cloned());
        } else if a.starts_with('-') && a.len() > 1 {
            flags.push(a.clone());
            if !a.contains('=') && VALUE_FLAGS.contains(&a.as_str()) {
                flags.extend(rest.next().cloned());
            }
        } else {
            words.push(a.clone());
        }
    }
    (flags, words.join(" ").trim().to_owned())
}

/// The value of `--name value` or `--name=value`. Empty when absent.
fn flag_value<'a>(args: &'a [String], name: &str) -> &'a str {
    for (i, a) in args.iter().enumerate() {
        if a == name && i + 1 < args.len() {
            return &args[i + 1];
        }
        if let Some(v) = a.strip_prefix(name).and_then(|r| r.strip_prefix('=')) {
            return v;
        }
    }
    ""
}

/// The launch arguments and the prompt. The prompt is never a launch argument.
fn plan(args: &[String], model: Option<&str>) -> (Vec<String>, String) {
    let (flags, prompt) = split(args);
    let mut launch = Vec::new(); // no-mut: the defaults are appended
    for (name, value) in model.map(|m| ("--model", m)).into_iter().chain([("--agent", AGENT)]) {
        if flag_value(&flags, name).is_empty() {
            launch.extend([name.to_owned(), value.to_owned()]);
        }
    }
    launch.extend(flags);
    (launch, prompt)
}

fn is_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file())
}

/// Fails unless `lead.md` is in `home/.claude/agents` or in `.claude/agents` of `cwd` or a parent below home.
fn check_agent(at: &Where<'_>) -> Result<(), Failure> {
    let rel = Path::new(".claude").join("agents").join(AGENT_FILE);
    let home_hit = at.home.is_some_and(|h| !h.as_os_str().is_empty() && is_file(&h.join(&rel)));
    let found = home_hit || at.cwd.ancestors().take_while(|d| Some(*d) != at.home).any(|d| is_file(&d.join(&rel)));
    if found { Ok(()) } else { Err(MISSING.into()) }
}

/// Runs `lead` for a given search place. Only the help and the agent check run before any daemon call.
pub fn start(
    args: &LeadArgs,
    at: &Where<'_>,
    env: &HookEnv,
    term: Terminal,
    out: &mut impl Write,
) -> Result<ExitCode, Failure> {
    if wants_help(&args.joined()) {
        output::text(out, USAGE)?;
        return Ok(ExitCode::SUCCESS);
    }
    check_agent(at)?;
    let (launch, prompt) = plan(&args.joined(), at.model);
    let req = Request { cwd: None, claude: &launch, attach: Attach::Auto, json: false, adopt: None };
    new_task::run_with_prompt(env, &req, &prompt, term, out)
}

/// The thin entry: reads the home folder, the current folder and the config of this process.
pub fn run(args: &LeadArgs, env: &HookEnv, term: Terminal, out: &mut impl Write) -> Result<ExitCode, Failure> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let cwd = std::env::current_dir().map_err(|e| format!("read the current directory: {e}"))?;
    let dirs = Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir()).ok();
    let model = dirs.and_then(|d| folders::lead_model(&d.config));
    start(args, &Where { home: home.as_deref(), cwd: &cwd, model: model.as_deref() }, env, term, out)
}

#[cfg(test)]
#[path = "lead_cmd_tests.rs"]
mod tests;
