//! A strict subset of YAML: the keys the task folders need, read from the text of `config.yaml`.
//!
//! Two-level maps, comments, blank lines, and plain, single-quoted or double-quoted scalars.
//! Other sections and keys are skipped, with everything nested under them. An error names the key and
//! the line, never a value from the text.

use alloc::string::String;
use core::fmt;

use crate::folder;

mod agent;
mod recovery;
mod telegram;
pub use agent::{Agent, DEFAULT_USER_MAX_CHARS};
pub use recovery::{Recovery, TERMINAL_PRESENCE_DEFAULT_S};
pub use telegram::Telegram;

/// The largest text this parser reads. A bigger file is refused.
pub const MAX_BYTES: usize = 256 * 1024;

/// When the folder of a task appears. Only the planned path uses this today.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateFolder {
    OnDemand,
    Always,
}

/// The keys this work reads. `None` means the key is absent, null or blank, so the default holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    pub tasks_root: Option<String>,
    /// The line of `workspace.tasks`, for a check made after parsing.
    pub tasks_root_line: usize,
    pub task_directory: Option<String>,
    pub create_folder: Option<CreateFolder>,
    pub archive_folder: Option<bool>,
    pub archive_dir: Option<String>,
    pub rename_folder: Option<bool>,
    /// The model `lobstah lead` starts the planning session with.
    pub lead_model: Option<String>,
    pub telegram: Telegram,
    pub recovery: Recovery,
    pub agent: Agent,
}

/// A refused text. `key` is a key name or `file`. `line` is 1-based, or 0 for the whole file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub key: &'static str,
    pub line: usize,
    pub reason: &'static str,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}: {}", self.key, self.reason)
        } else {
            write!(f, "{} at line {}: {}", self.key, self.line, self.reason)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Unknown,
    Workspace,
    Tasks,
    Telegram,
    Recovery,
    Agent,
}

#[derive(Clone, Debug)]
struct State {
    section: Section,
    child_indent: Option<usize>,
    /// Lines deeper than this belong to a block scalar and may hold anything.
    block_above: Option<usize>,
    seen: [bool; 5],
    keys: u8,
    recovery_keys: u8,
    telegram_keys: u16,
    agent_keys: u16,
    config: Config,
}

fn fail<T>(key: &'static str, line: usize, reason: &'static str) -> Result<T, ConfigError> {
    Err(ConfigError { key, line, reason })
}

/// A key and the text after its colon. The colon ends a plain key at the end of the line or before a space.
fn split_key(body: &str) -> Option<(&str, &str)> {
    let quote = body.chars().next().filter(|c| matches!(c, '"' | '\''));
    let end = match quote {
        Some(q) => 1 + body.get(1..)?.find(q)? + 1,
        None => body.char_indices().find_map(|(i, c)| {
            let next = body.get(i + 1..)?;
            (c == ':' && (next.is_empty() || next.starts_with(' '))).then_some(i)
        })?,
    };
    let rest = body.get(end..)?.strip_prefix(':').filter(|r| quote.is_none() || r.is_empty() || r.starts_with(' '));
    let key = body.get(..end).filter(|_| quote.is_some() || rest.is_some())?;
    Some((key, rest.or_else(|| body.get(end + 1..))?))
}

/// The text after a closing quote may only be blank or a comment.
fn tail_ok(tail: &str) -> bool {
    let t = tail.trim_start_matches(' ');
    t.is_empty() || (t.len() < tail.len() && t.starts_with('#'))
}

fn double_quoted(inner: &str) -> Result<String, &'static str> {
    let mut chars = inner.char_indices(); // no-mut: next needs &mut
    let mut out = String::new(); // no-mut: built char by char
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => {
                return if tail_ok(inner.get(i + 1..).unwrap_or("")) { Ok(out) } else { Err("text after the quote") };
            }
            '\\' => match chars.next().map(|(_, e)| e) {
                Some(e @ ('\\' | '"' | '/')) => out.push(e),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                _ => return Err("unsupported escape"),
            },
            other => out.push(other),
        }
    }
    Err("unterminated quote")
}

fn single_quoted(inner: &str) -> Result<String, &'static str> {
    let mut chars = inner.char_indices().peekable(); // no-mut: peek needs &mut
    let mut out = String::new(); // no-mut: built char by char
    while let Some((i, c)) = chars.next() {
        match (c, chars.peek()) {
            ('\'', Some((_, '\''))) => {
                chars.next();
                out.push('\'');
            }
            ('\'', _) => {
                return if tail_ok(inner.get(i + 1..).unwrap_or("")) { Ok(out) } else { Err("text after the quote") };
            }
            _ => out.push(c),
        }
    }
    Err("unterminated quote")
}

/// The scalar after a colon. A null is an empty value, `~` or `null` in any case, as plain text.
enum Scalar {
    Null,
    Plain(String),
    Quoted(String),
}

fn scalar(rest: &str) -> Result<Scalar, &'static str> {
    let text = rest.trim_start_matches(' ');
    match text.chars().next() {
        None | Some('#') => Ok(Scalar::Null),
        Some('"') => double_quoted(&text[1..]).map(Scalar::Quoted),
        Some('\'') => single_quoted(&text[1..]).map(Scalar::Quoted),
        Some('|' | '>' | '&' | '*' | '!' | '[' | '{' | '%' | '@' | '`') => Err("the value is not a plain scalar"),
        Some(_) => {
            let cut = text.find(" #").map_or(text, |i| &text[..i]).trim_end();
            Ok(if matches!(cut, "~" | "null" | "Null" | "NULL") { Scalar::Null } else { Scalar::Plain(cut.into()) })
        }
    }
}

/// `None` means use the default: a null or a blank value.
fn boolean(rest: &str) -> Result<Option<bool>, &'static str> {
    match scalar(rest)? {
        Scalar::Null => Ok(None),
        Scalar::Plain(v) => match v.as_str() {
            "true" | "True" | "TRUE" | "y" | "Y" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Ok(Some(true)),
            "false" | "False" | "FALSE" | "n" | "N" | "no" | "No" | "NO" | "off" | "Off" | "OFF" => Ok(Some(false)),
            _ => Err("the value must be a boolean such as true or false"),
        },
        Scalar::Quoted(_) => Err("the value must be a boolean such as true or false"),
    }
}

/// `None` means use the default: a null or a blank value.
fn text(rest: &str) -> Result<Option<String>, &'static str> {
    Ok(match scalar(rest)? {
        Scalar::Null => None,
        Scalar::Plain(v) | Scalar::Quoted(v) => Some(v).filter(|v| !v.trim().is_empty()),
    })
}

/// Stores one known key. A duplicate or a wrong value is an error. `keys` holds a bit for each key seen.
fn apply(
    config: Config,
    keys: u8,
    section: Section,
    key: &str,
    rest: &str,
    line: usize,
) -> Result<(Config, u8), ConfigError> {
    let (name, bit) = match (section, key) {
        (Section::Workspace, "tasks") => ("workspace.tasks", 1),
        (Section::Workspace, "task_directory") => ("workspace.task_directory", 2),
        (Section::Tasks, "create_folder") => ("tasks.create_folder", 4),
        (Section::Tasks, "archive_folder") => ("tasks.archive_folder", 8),
        (Section::Tasks, "archive_dir") => ("tasks.archive_dir", 16),
        (Section::Tasks, "rename_folder") => ("tasks.rename_folder", 32),
        (Section::Tasks, "lead_model") => ("tasks.lead_model", 64),
        _ => return Ok((config, keys)),
    };
    let at = |reason| ConfigError { key: name, line, reason };
    if keys & bit != 0 {
        return Err(at("the key appears twice"));
    }
    let config = match name {
        "workspace.tasks" => match text(rest).map_err(at)? {
            Some(v) => Config { tasks_root: Some(v), tasks_root_line: line, ..config },
            None => config,
        },
        "workspace.task_directory" => {
            let task_directory = text(rest).map_err(at)?;
            if let Some(v) = &task_directory {
                folder::check_template(v).map_err(at)?;
            }
            Config { task_directory, ..config }
        }
        "tasks.create_folder" => {
            let create_folder = match text(rest).map_err(at)?.as_deref() {
                None => None,
                Some("on_demand") => Some(CreateFolder::OnDemand),
                Some("always") => Some(CreateFolder::Always),
                Some(_) => return Err(at("the value must be on_demand or always")),
            };
            Config { create_folder, ..config }
        }
        "tasks.archive_folder" => Config { archive_folder: boolean(rest).map_err(at)?, ..config },
        "tasks.archive_dir" => Config { archive_dir: text(rest).map_err(at)?, ..config },
        "tasks.lead_model" => Config { lead_model: text(rest).map_err(at)?, ..config },
        _ => Config { rename_folder: boolean(rest).map_err(at)?, ..config },
    };
    Ok((config, keys | bit))
}

fn is_block(rest: &str) -> bool {
    matches!(rest.trim_start_matches(' ').chars().next(), Some('|' | '>'))
}

/// A line at indent 0 opens a section.
fn open_section(st: State, key: &str, rest: &str, line: usize) -> Result<State, ConfigError> {
    let inline = !rest.trim_start_matches(' ').is_empty() && !rest.trim_start_matches(' ').starts_with('#');
    let (section, name, slot) = match key {
        "workspace" => (Section::Workspace, "workspace", 0),
        "tasks" => (Section::Tasks, "tasks", 1),
        "telegram" => (Section::Telegram, "telegram", 2),
        // An inline `recovery:` or `agent:` value is ignored, as before the section was read. A repeated map section is an error, as for the others.
        "recovery" if !inline => (Section::Recovery, "recovery", 3),
        "agent" if !inline => (Section::Agent, "agent", 4),
        _ => {
            let block_above = is_block(rest).then_some(0);
            return Ok(State { section: Section::Unknown, child_indent: None, block_above, ..st });
        }
    };
    if st.seen[slot] {
        return fail(name, line, "the section appears twice");
    }
    if inline {
        return fail(name, line, "the section must be a map");
    }
    let mut seen = st.seen; // no-mut: one slot changes
    seen[slot] = true;
    Ok(State { section, child_indent: None, seen, ..st })
}

fn step(st: State, line: usize, raw: &str) -> Result<State, ConfigError> {
    let body = raw.trim_start_matches(' ');
    if body.trim().is_empty() {
        return Ok(st);
    }
    let indent = raw.len() - body.len();
    let st = match st.block_above {
        Some(k) if indent > k => return Ok(st),
        Some(_) => State { block_above: None, ..st },
        None => st,
    };
    if body.starts_with('\t') {
        return fail("file", line, "a tab in the indent");
    }
    if body.starts_with('#') || body.starts_with("- ") || body == "-" || body.starts_with("---") {
        return Ok(st);
    }
    let Some((key, rest)) = split_key(body) else {
        return if indent == 0 { fail("file", line, "the line is not a key") } else { Ok(st) };
    };
    if indent == 0 {
        return open_section(st, key, rest, line);
    }
    let name = match st.section {
        Section::Workspace => "workspace",
        Section::Telegram => "telegram",
        Section::Recovery => "recovery",
        Section::Agent => "agent",
        _ => "tasks",
    };
    if st.section == Section::Unknown {
        return Ok(State { block_above: is_block(rest).then_some(indent), ..st });
    }
    let child = st.child_indent.unwrap_or(indent);
    if indent > child {
        return Ok(st);
    }
    if indent < child {
        return fail(name, line, "the key is at the wrong indent");
    }
    let block_above = is_block(rest).then_some(indent);
    if st.section == Section::Telegram {
        let (config, telegram_keys) = telegram::apply(st.config, st.telegram_keys, key, rest, line)?;
        return Ok(State { child_indent: Some(child), block_above, config, telegram_keys, ..st });
    }
    if st.section == Section::Agent {
        let (config, agent_keys) = agent::apply(st.config, st.agent_keys, key, rest, line)?;
        return Ok(State { child_indent: Some(child), block_above, config, agent_keys, ..st });
    }
    if st.section == Section::Recovery {
        let (config, recovery_keys) = recovery::apply(st.config, st.recovery_keys, key, rest, line)?;
        return Ok(State { child_indent: Some(child), block_above, config, recovery_keys, ..st });
    }
    let (config, keys) = apply(st.config, st.keys, st.section, key, rest, line)?;
    Ok(State { child_indent: Some(child), block_above, config, keys, ..st })
}

/// Reads the known keys. The first problem ends it.
///
/// # Errors
///
/// Fails with the key and the line of a text that is too large, has a tab in an indent, repeats a known
/// key, puts one at the wrong indent, or gives one a value of the wrong kind. A null or blank value is not an error.
pub fn parse(source: &str) -> Result<Config, ConfigError> {
    if source.len() > MAX_BYTES {
        return fail("file", 0, "the file is larger than 256 KiB");
    }
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let start = State {
        section: Section::Unknown,
        child_indent: None,
        block_above: None,
        seen: [false; 5],
        keys: 0,
        recovery_keys: 0,
        telegram_keys: 0,
        agent_keys: 0,
        config: Config::default(),
    };
    let st = source.lines().enumerate().try_fold(start, |st, (i, raw)| step(st, i + 1, raw))?;
    agent::validate(&st.config.agent)?;
    Ok(st.config)
}

#[cfg(test)]
mod agent_tests;
#[cfg(test)]
mod tests;
