//! `lobstah learn`: append one typed entry to the daily memory file of the agent workspace (SPEC 4.1.4).
//!
//! `execute` takes the workspace root and the local day as arguments. Only `run` reads the environment and the clock.

use std::error::Error;
use std::fs::{DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use clap::Args;
use serde_json::json;

use lobstah_core::config::Agent;

use crate::hook_permission::start as hook_start;
use crate::{agent_files, output};

const TYPES: [&str; 7] = ["pattern", "pitfall", "preference", "architecture", "tool", "operational", "investigation"];
const SOURCES: [&str; 3] = ["observed", "user-stated", "inferred"];
const DEFAULT_CONFIDENCE: i64 = 5;
const MAX_CHARS: usize = 2000;
const FILE_MODE: u32 = 0o600;
const DIR_MODE: u32 = 0o700;

/// The arguments of `learn`. The command reads its own flags so every error text is the Go text.
#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct LearnArgs {
    /// Flags `--type`, `--confidence`, `--source`, `--task`, then the entry text
    #[arg(num_args = 0.., allow_hyphen_values = true, trailing_var_arg = true)]
    args: Vec<String>,
}

/// One entry, as checked and ready to write.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: String,
    pub confidence: i64,
    pub source: String,
    pub text: String,
    pub task: String,
}

/// What the command line asked for: the entry and the `--task` selector.
#[derive(Debug)]
pub struct Parsed {
    pub entry: Entry,
    pub selector: String,
}

fn usage() -> String {
    format!(
        "learn: record one thing worth keeping\n\nusage: lobstah learn --type <type> [--confidence 1-10] [--source <source>] [--task <task>] <text>\n\n  --type        {}\n  --confidence  1 to 10, default {}\n  --source      {}, default {}\n  --task        attribute the entry to a task\n\nThe entry is appended to the agent workspace's memory/YYYY-MM-DD.md, which the\nnext session reads back. Existing entries are never rewritten.",
        TYPES.join(" | "),
        DEFAULT_CONFIDENCE,
        SOURCES.join(" | "),
        SOURCES[0],
    )
}

/// Folds a value onto one line: every run of white space becomes one space, and the ends are trimmed.
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Checks and normalizes an entry, in the order type, source, confidence, text, length.
fn validate(raw: &Entry) -> Result<Entry, String> {
    let kind = raw.kind.trim().to_lowercase();
    if kind.is_empty() {
        return Err(format!("learn: --type is required, one of {}", TYPES.join(", ")));
    }
    if !TYPES.contains(&kind.as_str()) {
        return Err(format!("learn: unknown type {kind:?}, want one of {}", TYPES.join(", ")));
    }
    let source = match raw.source.trim().to_lowercase() {
        s if s.is_empty() => SOURCES[0].to_owned(),
        s => s,
    };
    if !SOURCES.contains(&source.as_str()) {
        return Err(format!("learn: unknown source {source:?}, want one of {}", SOURCES.join(", ")));
    }
    let confidence = if raw.confidence == 0 { DEFAULT_CONFIDENCE } else { raw.confidence };
    if !(1..=10).contains(&confidence) {
        return Err(format!("learn: confidence {confidence} is outside 1 to 10"));
    }
    let text = collapse(&raw.text);
    if text.is_empty() {
        return Err("learn: nothing to record".to_owned());
    }
    let chars = text.chars().count();
    if chars > MAX_CHARS {
        return Err(format!(
            "learn: entry is {chars} characters, over the {MAX_CHARS} limit; put it in the task folder instead"
        ));
    }
    Ok(Entry { kind, confidence, source, text, task: collapse(&raw.task) })
}

/// Reads the flags. Everything that is not a flag is the entry text. The entry is checked before this returns.
///
/// # Errors
///
/// Fails with the usage text, a flag error or a validation error.
pub fn parse(args: &[String]) -> Result<Parsed, String> {
    // no-mut: filled flag by flag
    let mut raw =
        Entry { kind: String::new(), confidence: 0, source: String::new(), text: String::new(), task: String::new() };
    let mut selector = String::new(); // no-mut: set by --task
    let mut text: Vec<&str> = Vec::new(); // no-mut: collects the words
    let mut i = 0; // no-mut: index into args, moved by a value flag
    while i < args.len() {
        let arg = &args[i];
        let (name, inline) = match arg.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (arg.as_str(), None),
        };
        // no-mut: advances the index
        let mut value = || -> Result<String, String> {
            if let Some(v) = inline {
                return Ok(v.to_owned());
            }
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("learn: {name} needs a value"))
        };
        match name {
            "--type" | "-t" => raw.kind = value()?,
            "--confidence" | "-c" => {
                let v = value()?;
                raw.confidence = v.parse::<i64>().map_err(|_| format!("learn: confidence {v:?} is not a number"))?;
            }
            "--source" | "-s" => raw.source = value()?,
            "--task" => selector = value()?,
            "--help" | "-h" => return Err(usage()),
            _ if arg.starts_with("--") => return Err(format!("learn: unknown flag {arg}")),
            _ => text.push(arg),
        }
        i += 1;
    }
    raw.text = text.join(" ");
    if raw.text.trim().is_empty() && raw.kind.trim().is_empty() {
        return Err(usage());
    }
    Ok(Parsed { entry: validate(&raw)?, selector })
}

/// The one line an entry is stored as.
fn render(e: &Entry) -> String {
    let task = if e.task.is_empty() { String::new() } else { format!(", task: {}", e.task) };
    format!("- **{}** (confidence {}, {}{task}) {}", e.kind, e.confidence, e.source, e.text)
}

/// Appends the line to `<root>/memory/<day>.md`. Returns the path and the line.
fn append(root: &Path, day: &str, entry: &Entry) -> Result<(PathBuf, String), String> {
    let dir = root.join("memory");
    let path = dir.join(format!("{day}.md"));
    let line = render(entry);
    DirBuilder::new()
        .recursive(true)
        .mode(DIR_MODE)
        .create(&dir)
        .map_err(|e| format!("create the memory directory: {e}"))?;
    let mut file = OpenOptions::new() // no-mut: write_all needs a mutable handle
        .append(true)
        .create(true)
        .mode(FILE_MODE)
        .open(&path)
        .map_err(|e| format!("open the daily memory file: {e}"))?;
    file.write_all(format!("{line}\n").as_bytes()).map_err(|e| format!("write the daily memory file: {e}"))?;
    Ok((path, line))
}

/// Writes a checked entry and prints the line and the path. `title` turns a `--task` selector into a task title.
///
/// # Errors
///
/// Fails when there is no workspace root or the file cannot be written.
pub fn execute(
    out: &mut impl Write,
    root: Option<&Path>,
    day: &str,
    parsed: Parsed,
    title: &dyn Fn(&str) -> Option<String>,
) -> Result<(), Box<dyn Error>> {
    let Some(root) = root.filter(|r| !r.as_os_str().is_empty()) else {
        return Err("learn: no agent workspace configured".into());
    };
    let Parsed { mut entry, selector } = parsed; // no-mut: the task title is filled in
    if !selector.trim().is_empty() {
        entry.task = title(selector.trim()).map(|t| collapse(&t)).unwrap_or_default();
    }
    let (path, line) = append(root, day, &entry)?;
    output::line(out, &line)?;
    output::line(out, &path.display().to_string())?;
    Ok(())
}

/// The task title for a selector, from the daemon. Any failure gives `None`, so the entry is written without a task.
fn daemon_title(selector: &str) -> Option<String> {
    let got = crate::cli::call("task.get", &json!({"selector": selector})).ok()?;
    got["task"]["title"].as_str().map(str::to_owned)
}

/// Runs `learn` with the real environment and clock.
///
/// # Errors
///
/// Fails with a usage, validation, config or file error.
pub fn run(args: &LearnArgs, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let parsed = parse(&args.args)?;
    let dirs = crate::paths::Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir())?;
    let config: Agent = hook_start::read_config(&dirs.config).ok_or("learn: the config file could not be read")?;
    let home = std::env::var("HOME").ok();
    let env = std::env::var(agent_files::WORKSPACE_ENV).ok();
    let root = agent_files::workspace_root(&config, env.as_deref(), home.as_deref(), &dirs.config);
    let local = hook_start::local_now(std::env::var("TZ").ok().as_deref());
    let day = hook_start::local_days(local, 1).pop().unwrap_or_default();
    execute(out, root.as_deref(), &day, parsed, &daemon_title)
}

#[cfg(test)]
mod tests;
