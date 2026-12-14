//! `lobstah find`: search turns and documents through the daemon (SPEC 72.8). With no daemon or no index it scans the task folders.

use std::cell::Cell;
use std::error::Error;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::Args;
use serde_json::{Value, json};

use lobstah_claude::hooks::HookEnv;
use lobstah_core::search::{CLOSE, OPEN};
use lobstah_rpc as rpc;

use crate::current;
use crate::folders;
use crate::output;
use crate::paths::Dirs;
use crate::run_cmd::Usage;

mod scan;

type Failure = Box<dyn Error>;

const DEFAULT_LIMIT: usize = 10;
const USAGE: &str = "usage: lobstah find [--limit N | -n N] [--reindex] [--json] <query words...>";
const HELP: &str = "usage: lobstah find [--limit N | -n N] [--reindex] [--json] <query words...>\n\n\
Search finished turns and task documents. Words join into one query. AND, OR, NOT and \"quoted phrases\" work.\n\n\
  -n, --limit N  most hits to print, default 10\n\
      --reindex  rebuild the whole index first\n\
      --json     print the daemon result as indented JSON\n\
  -h, --help     print this text";
const MARK_ON: &str = "\u{1b}[1;33m";
const MARK_OFF: &str = "\u{1b}[0m";
const INDENT: &str = "           ";

/// The arguments of `find`. The command parses its own words so its errors match the spec.
#[derive(Args, Debug)]
#[command(disable_help_flag = true)]
pub struct FindArgs {
    /// Flags and query words
    #[arg(num_args = 0.., trailing_var_arg = true, allow_hyphen_values = true)]
    words: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reindex {
    Yes,
    No,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Json,
    Text,
}

/// Whether match markers become styling. Off for a pipe and when `NO_COLOR` is set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Highlight {
    On,
    Off,
}

impl Highlight {
    fn detect() -> Self {
        if std::env::var_os("NO_COLOR").is_none() && std::io::stdout().is_terminal() { Self::On } else { Self::Off }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Help,
    Search { query: String, limit: usize, reindex: Reindex, format: Format },
}

struct Draft {
    limit: usize,
    reindex: Reindex,
    format: Format,
    words: Vec<String>,
}

fn limit_of(text: &str) -> Result<usize, Failure> {
    match text.parse::<usize>() {
        Ok(n) if n > 0 && i64::try_from(n).is_ok() && !text.starts_with('+') => Ok(n),
        _ => Err(format!("find: --limit \"{}\" is not a positive number", clean(text, Highlight::Off)).into()),
    }
}

fn scan(rest: &[String], acc: Draft) -> Result<Plan, Failure> {
    let Some((head, tail)) = rest.split_first() else {
        let query = acc.words.join(" ");
        if query.trim().is_empty() {
            return Err(Usage::new(USAGE).into());
        }
        return Ok(Plan::Search { query, limit: acc.limit, reindex: acc.reindex, format: acc.format });
    };
    match head.as_str() {
        "--help" | "-h" => Ok(Plan::Help),
        "--reindex" => scan(tail, Draft { reindex: Reindex::Yes, ..acc }),
        "--json" => scan(tail, Draft { format: Format::Json, ..acc }),
        "--limit" | "-n" => match tail.split_first() {
            None => Err("find: --limit needs a value".into()),
            Some((value, after)) => scan(after, Draft { limit: limit_of(value)?, ..acc }),
        },
        flag if flag.starts_with("--limit=") => {
            scan(tail, Draft { limit: limit_of(&flag["--limit=".len()..])?, ..acc })
        }
        flag if flag.starts_with("--") => Err(format!("find: unknown flag {}", clean(flag, Highlight::Off)).into()),
        word => scan(tail, Draft { words: acc.words.into_iter().chain([word.to_owned()]).collect(), ..acc }),
    }
}

fn plan(words: &[String]) -> Result<Plan, Failure> {
    scan(words, Draft { limit: DEFAULT_LIMIT, reindex: Reindex::No, format: Format::Text, words: Vec::new() })
}

/// Bidi format characters, which can reorder terminal text.
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Makes stored text safe to print. Control and bidi characters become spaces. A match marker becomes styling or nothing.
pub(crate) fn clean(text: &str, highlight: Highlight) -> String {
    // no-mut: built char by char
    let mut out = String::with_capacity(text.len());
    let mut open = false; // no-mut: tracks an unclosed style
    for c in text.chars() {
        match (c, highlight) {
            (OPEN, Highlight::On) => {
                open = true;
                out.push_str(MARK_ON);
            }
            (CLOSE, Highlight::On) => {
                open = false;
                out.push_str(MARK_OFF);
            }
            (OPEN | CLOSE, Highlight::Off) => {}
            (c, _) if c.is_control() || is_bidi(c) => out.push(' '),
            (c, _) => out.push(c),
        }
    }
    if open {
        out.push_str(MARK_OFF);
    }
    out
}

/// The `YYYY-MM-DD` of a stamp. The stamp is UTC. Blank when it is empty or not a date.
fn date_of(stamp: &str) -> &str {
    let ok = crate::timefmt::epoch_secs(stamp).is_some();
    if ok { stamp.get(..10).unwrap_or("") } else { "" }
}

fn hit_lines(hit: &Value, highlight: Highlight) -> Vec<String> {
    let text = |k: &str| hit[k].as_str().unwrap_or("");
    let head = format!(
        "{:<10} {:<10}  {}",
        clean(text("kind"), Highlight::Off),
        date_of(text("stamp")),
        clean(text("title"), Highlight::Off)
    );
    let snippet = (!text("snippet").is_empty()).then(|| format!("{INDENT}{}", clean(text("snippet"), highlight)));
    let path = (!text("path").is_empty()).then(|| format!("{INDENT}{}", clean(text("path"), Highlight::Off)));
    [Some(head), snippet, path].into_iter().flatten().collect()
}

/// The text for a `search.query` result: lines for stdout and lines for stderr.
fn human(got: &Value, query: &str, highlight: Highlight) -> (Vec<String>, Vec<String>) {
    let sync = got["sync_error"].as_str().unwrap_or("");
    let safe_sync = clean(sync, Highlight::Off);
    if got["index_empty"].as_bool() == Some(true) {
        let head = "no search index yet. Run `lobstah find --reindex <query>` to build it".to_owned();
        let warn = [head].into_iter().chain((!sync.is_empty()).then_some(safe_sync)).collect();
        return (Vec::new(), warn);
    }
    let warn = if sync.is_empty() { Vec::new() } else { vec![format!("the index may be stale: {safe_sync}")] };
    let hits = got["hits"].as_array().map_or(&[][..], Vec::as_slice);
    if hits.is_empty() {
        let rows = got["index_rows"].as_u64().unwrap_or(0);
        let none = format!("nothing matched \"{}\" in {rows} indexed rows", clean(query, Highlight::Off));
        return (vec![none], warn);
    }
    (hits.iter().flat_map(|h| hit_lines(h, highlight)).collect(), warn)
}

fn reindex_line(done: &Value) -> String {
    let n = |k: &str| done[k].as_u64().unwrap_or(0);
    format!("indexed {} rows from {} turns and {} documents", n("rows"), n("turns"), n("documents"))
}

/// The same error with control characters removed from its text. The variant stays.
pub(crate) fn safe_error(e: Failure) -> Failure {
    let off = |text: &str| clean(text, Highlight::Off);
    let io_of = |e: &io::Error| io::Error::new(e.kind(), off(&e.to_string()));
    match e.downcast::<rpc::CallError>() {
        Ok(call) => Box::new(match *call {
            rpc::CallError::Remote(w) => rpc::CallError::Remote(rpc::WireError { message: off(&w.message), ..w }),
            rpc::CallError::BadReply(why) => rpc::CallError::BadReply(off(&why)),
            rpc::CallError::Connect { path, source } => {
                rpc::CallError::Connect { path: off(&path.to_string_lossy()).into(), source: io_of(&source) }
            }
            rpc::CallError::Io(source) => rpc::CallError::Io(io_of(&source)),
            rpc::CallError::Frame(rpc::FrameError::Io(source)) => {
                rpc::CallError::Frame(rpc::FrameError::Io(io_of(&source)))
            }
            other => other,
        }),
        Err(other) if other.is::<Usage>() => other,
        Err(other) => off(&other.to_string()).into(),
    }
}

type Call<'a> = &'a dyn Fn(&str, &Value) -> Result<Value, Failure>;

fn search(
    call: Call<'_>,
    plan: &Plan,
    highlight: Highlight,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<(), Failure> {
    let Plan::Search { query, limit, reindex, format } = plan else {
        return Ok(output::line(out, HELP)?);
    };
    if *reindex == Reindex::Yes {
        let done = call("search.reindex", &json!({})).map_err(safe_error)?;
        if *format == Format::Text {
            output::line(err, &reindex_line(&done))?;
        }
    }
    let shown = if *format == Format::Json { Highlight::Off } else { highlight };
    let params = json!({"query": query, "limit": limit, "highlight": shown == Highlight::On});
    let got = call("search.query", &params).map_err(safe_error)?;
    if *format == Format::Json {
        return Ok(output::line(out, &serde_json::to_string_pretty(&got)?)?);
    }
    let (lines, warnings) = human(&got, query, shown);
    for w in warnings {
        output::line(err, &w)?;
    }
    for l in lines {
        output::line(out, &l)?;
    }
    Ok(())
}

/// The tasks root from the config file. `None` when no `workspace.tasks` is set.
fn tasks_root() -> Option<PathBuf> {
    let dirs = Dirs::resolve(|name| std::env::var_os(name), |path| path.is_dir()).ok()?;
    let home = std::env::var("HOME").ok();
    match folders::load(&dirs.config, home.as_deref()) {
        folders::Loaded::Plan(r) => Some(r.root.into()),
        folders::Loaded::Absent | folders::Loaded::Off(_) => None,
    }
}

/// Prints the fallback result: per folder its name, its best line if any and its path.
fn grep_tree(root: Option<&Path>, query: &str, limit: usize, out: &mut impl Write) -> Result<(), Failure> {
    let Some(root) = root.filter(|r| !r.as_os_str().is_empty()) else {
        return Err("find: no task directory configured".into());
    };
    let terms: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
    if terms.is_empty() {
        return Err("find: nothing to search for".into());
    }
    let found = scan::scan(root, &terms, limit).map_err(|e| clean(&e.to_string(), Highlight::Off))?;
    if found.is_empty() {
        let none = format!("nothing matched \"{}\" in the task tree", clean(query, Highlight::Off));
        return Ok(output::line(out, &none)?);
    }
    for f in found {
        output::line(out, &format!("{:<10} {}", "folder", clean(&f.folder, Highlight::Off)))?;
        if !f.line.is_empty() {
            output::line(out, &format!("{INDENT}{}", clean(&f.line, Highlight::Off)))?;
        }
        output::line(out, &format!("{INDENT}{}", clean(&root.join(&f.folder).to_string_lossy(), Highlight::Off)))?;
    }
    Ok(())
}

fn daemon_unreachable(e: &Failure) -> bool {
    e.downcast_ref::<rpc::CallError>().is_some_and(|c| matches!(c, rpc::CallError::Connect { .. }))
}

/// Runs `lobstah find`. Exit 0 whether or not anything matched.
///
/// With no daemon, or an empty index, the text form scans the task folders instead.
///
/// # Errors
///
/// Fails with [`Usage`] for no query, with a `find:` message for a bad flag, and with the daemon error otherwise.
pub fn run(args: &FindArgs, env: &HookEnv, out: &mut impl Write, err: &mut impl Write) -> Result<(), Failure> {
    let plan = plan(&args.words)?;
    let empty = Cell::new(false);
    let call = |m: &str, p: &Value| {
        let got = current::call(env, m, p);
        if m == "search.query" && got.as_ref().is_ok_and(|v| v["index_empty"].as_bool() == Some(true)) {
            empty.set(true);
        }
        got
    };
    let first = search(&call, &plan, Highlight::detect(), out, err);
    let Plan::Search { query, limit, format: Format::Text, .. } = &plan else { return first };
    match first {
        Err(e) if daemon_unreachable(&e) => {
            output::line(err, "the daemon is not running; scanning the task tree instead")?;
            grep_tree(tasks_root().as_deref(), query, *limit, out)
        }
        Ok(()) if empty.get() => {
            output::line(err, "scanning the task tree instead")?;
            grep_tree(tasks_root().as_deref(), query, *limit, out)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests;
