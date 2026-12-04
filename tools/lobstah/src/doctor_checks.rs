//! The `doctor` checks. Each one is a pure function over facts, so a unit test needs no machine.

use std::path::Path;

use crate::doctor_facts::{Doc, Node, Ping, Place, Run, Sessions, Tool};
use lobstah_claude::settings;

/// How one check ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Skip,
}

impl Status {
    pub const fn word(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Skip => "skip",
        }
    }
}

/// One line of the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
    pub fix: Option<String>,
}

impl Check {
    fn make(name: &'static str, status: Status, detail: String, fix: Option<String>) -> Self {
        Self { name, status, detail, fix }
    }

    pub fn ok(name: &'static str, detail: String) -> Self {
        Self::make(name, Status::Ok, detail, None)
    }

    pub fn warn(name: &'static str, detail: String, fix: String) -> Self {
        Self::make(name, Status::Warn, detail, Some(fix))
    }

    pub fn fail(name: &'static str, detail: String, fix: String) -> Self {
        Self::make(name, Status::Fail, detail, Some(fix))
    }

    pub fn skip(name: &'static str, reason: &str) -> Self {
        Self::make(name, Status::Skip, reason.to_owned(), None)
    }
}

const MIN_TMUX: (u32, u32) = (3, 2);

pub fn binary(exe: Option<&Path>, version: &str) -> Check {
    match exe {
        Some(p) => Check::ok("binary", format!("{} {version}", p.display())),
        None => Check::fail(
            "binary",
            "cannot resolve the path of this program".to_owned(),
            "run lobstah by its full path".to_owned(),
        ),
    }
}

/// Which directory a check looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirKind {
    Config,
    State,
}

pub fn dir(kind: DirKind, path: Result<&Path, &str>, env: Option<&str>, node: &Node) -> Check {
    let name = if kind == DirKind::State { "state dir" } else { "config dir" };
    let path = match path {
        Ok(p) => p,
        Err(why) => {
            return Check::fail(
                name,
                why.to_owned(),
                "set HOME, or the LOBSTAH_*_DIR variable, to an absolute path".to_owned(),
            );
        }
    };
    let shown = env.map_or_else(|| path.display().to_string(), |e| format!("{} (from {e})", path.display()));
    match node {
        Node::Missing => Check::warn(
            name,
            format!("{shown} does not exist yet"),
            "start the daemon, it creates the directory".to_owned(),
        ),
        Node::Dir { mode } if kind == DirKind::State && *mode != 0o700 => Check::fail(
            name,
            format!("{shown} has mode {mode:04o}, not 0700"),
            format!("run `chmod 700 {}`", path.display()),
        ),
        Node::Dir { .. } => Check::ok(name, shown),
        _ => Check::fail(
            name,
            format!("{shown} is not a directory"),
            format!("move the file at {} away", path.display()),
        ),
    }
}

/// The (major, minor) of `tmux -V` output such as `tmux 3.4`, `tmux 3.3a` or `tmux next-3.5`.
pub fn tmux_version(text: &str) -> Option<(u32, u32)> {
    let word = text.split_whitespace().nth(1)?.trim_start_matches("next-");
    let (major, rest) = word.split_once('.')?;
    let minor: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some((major.parse().ok()?, minor.parse().ok()?))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default().trim()
}

pub fn tmux(tool: &Tool) -> Check {
    let Some(path) = &tool.path else {
        return Check::fail("tmux", "not found on PATH".to_owned(), "install tmux 3.2 or newer".to_owned());
    };
    let at = path.display();
    match &tool.run {
        Run::Out(text) => match tmux_version(text) {
            Some(v) if v >= MIN_TMUX => Check::ok("tmux", format!("{at} ({})", first_line(text))),
            Some(_) => Check::warn(
                "tmux",
                format!("{at} ({}) is older than 3.2", first_line(text)),
                "upgrade tmux to 3.2 or newer, the popup and copy-command need it".to_owned(),
            ),
            None => {
                Check::warn("tmux", format!("{at}: cannot read the version"), "check that `tmux -V` works".to_owned())
            }
        },
        Run::Timeout => {
            Check::warn("tmux", format!("{at}: `tmux -V` timed out"), "check that `tmux -V` works".to_owned())
        }
        Run::Failed(e) => Check::warn(
            "tmux",
            format!("{at}: `tmux -V` failed: {}", first_line(e)),
            "check that `tmux -V` works".to_owned(),
        ),
        Run::NotRun => Check::skip("tmux", "version not read"),
    }
}

pub fn claude(tool: &Tool) -> Check {
    let Some(path) = &tool.path else {
        return Check::fail(
            "claude",
            "not found".to_owned(),
            "install Claude Code, or set LOBSTAH_CLAUDE_PATH to its path".to_owned(),
        );
    };
    let at = path.display();
    let fix = "check that `claude --version` works".to_owned();
    match &tool.run {
        Run::Out(text) if !first_line(text).is_empty() => Check::ok("claude", format!("{at} ({})", first_line(text))),
        Run::Out(_) => Check::warn("claude", format!("{at}: no version output"), fix),
        Run::Timeout => Check::warn("claude", format!("{at}: `--version` timed out"), fix),
        Run::Failed(e) => Check::warn("claude", format!("{at}: `--version` failed: {}", first_line(e)), fix),
        Run::NotRun => Check::skip("claude", "version not read"),
    }
}

pub fn daemon(socket: Result<&Path, &str>, ping: &Ping, own: &str) -> Check {
    let at = match socket {
        Ok(s) => s.display().to_string(),
        Err(why) => return Check::fail("daemon", why.to_owned(), "shorten the state directory path".to_owned()),
    };
    match ping {
        Ping::Down(why) => {
            Check::fail("daemon", format!("nothing answers on {at}: {why}"), "run `lobstah setup`".to_owned())
        }
        Ping::Answer(Some(v)) if v != own => Check::warn(
            "daemon",
            format!("{at} answers, version {v}, this binary is {own}"),
            "restart the daemon".to_owned(),
        ),
        Ping::Answer(Some(v)) => Check::ok("daemon", format!("{at} answers, version {v}")),
        Ping::Answer(None) => Check::ok("daemon", format!("{at} answers")),
    }
}

pub fn database(db: &Node, path: Option<&Path>, daemon_answered: bool) -> Check {
    let Some(path) = path else {
        return Check::skip("database", "the state dir is unknown");
    };
    if !daemon_answered {
        return Check::skip("database", "needs a running daemon");
    }
    let at = path.display().to_string();
    match db {
        Node::File { .. } => Check::ok("database", at),
        _ => {
            Check::warn("database", format!("{at} is missing, but the daemon answers"), "restart the daemon".to_owned())
        }
    }
}

pub fn tmux_server(socket: &str, tmux_usable: bool, sessions: &Sessions) -> Check {
    if !tmux_usable {
        return Check::skip("tmux server", "tmux is not available");
    }
    match sessions {
        Sessions::Count(0) => Check::ok("tmux server", format!("socket {socket}, 0 sessions")),
        Sessions::Count(1) => Check::ok("tmux server", format!("socket {socket}, 1 session")),
        Sessions::Count(n) => Check::ok("tmux server", format!("socket {socket}, {n} sessions")),
        Sessions::Error(e) => Check::warn(
            "tmux server",
            format!("socket {socket}: {}", first_line(e)),
            "check the tmux socket directory".to_owned(),
        ),
        Sessions::NotRun => Check::skip("tmux server", "not read"),
    }
}

/// The problems of a private file: not a file, or a mode other than 0600.
fn file_problems(doc: &Doc) -> Vec<&'static str> {
    match doc.node {
        Node::File { mode } if mode != 0o600 => vec!["mode is not 0600"],
        Node::File { .. } => Vec::new(),
        _ => vec!["is not a regular file"],
    }
}

/// The fix for a private file: set the mode, restart the daemon, or both.
fn fix_line(path: &Path, doc: &Doc, content_ok: bool) -> String {
    let mode_wrong = matches!(doc.node, Node::File { mode } if mode != 0o600);
    let chmod = format!("run `chmod 600 {}`", path.display());
    match (mode_wrong, content_ok) {
        (true, false) => format!("{chmod}, then restart the daemon"),
        (_, false) => "restart the daemon".to_owned(),
        _ => chmod,
    }
}

fn named(name: &'static str, place: &Place, judge: impl Fn(&'static str, &Path, &Doc) -> Check) -> Check {
    match place {
        Err(why) => Check::skip(name, why),
        Ok((path, doc)) => judge(name, path, doc),
    }
}

fn judged(name: &'static str, path: &Path, problems: &[&'static str], fix: &str) -> Check {
    if problems.is_empty() {
        return Check::ok(name, path.display().to_string());
    }
    Check::warn(name, format!("{}: {}", path.display(), problems.join(", ")), fix.to_owned())
}

pub fn claude_settings(place: &Place, exe: Option<&Path>) -> Check {
    named("claude settings", place, |name, path, doc| {
        let (Some(exe), true) = (exe, doc.node != Node::Missing) else {
            return match exe {
                None => Check::skip(name, "the path of this program is unknown"),
                Some(_) => Check::warn(
                    name,
                    format!("{} does not exist yet", path.display()),
                    "start the daemon, it writes the file".to_owned(),
                ),
            };
        };
        let want = settings::generate(&exe.to_string_lossy());
        let same = doc
            .text
            .as_deref()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
            .is_some_and(|have| have.get("hooks") == want.get("hooks"));
        let hook = if same { Vec::new() } else { vec!["hooks differ or name another binary"] };
        let fix = fix_line(path, doc, hook.is_empty());
        judged(name, path, &[file_problems(doc), hook].concat(), &fix)
    })
}

pub fn tmux_options(place: &Place, exe: Option<&Path>) -> Check {
    named("tmux options", place, |name, path, doc| {
        let (Some(exe), true) = (exe, doc.node != Node::Missing) else {
            return match exe {
                None => Check::skip(name, "the path of this program is unknown"),
                Some(_) => Check::warn(
                    name,
                    format!("{} does not exist yet", path.display()),
                    "start the daemon, it writes the file".to_owned(),
                ),
            };
        };
        let names_exe = doc.text.as_deref().is_some_and(|t| t.contains(exe.to_string_lossy().as_ref()));
        let bin = if names_exe { Vec::new() } else { vec!["does not name this binary"] };
        let fix = fix_line(path, doc, bin.is_empty());
        judged(name, path, &[file_problems(doc), bin].concat(), &fix)
    })
}

pub fn service(place: &Place, exe: Option<&Path>) -> Check {
    named("service", place, |name, path, doc| {
        let Some(exe) = exe else {
            return Check::skip(name, "the path of this program is unknown");
        };
        let fix = "run `lobstah setup`".to_owned();
        if doc.node == Node::Missing {
            return Check::warn(name, format!("{} does not exist", path.display()), fix);
        }
        match &doc.text {
            Some(t) if t.contains(exe.to_string_lossy().as_ref()) => Check::ok(name, path.display().to_string()),
            Some(_) => Check::warn(name, format!("{} names another binary", path.display()), fix),
            None => Check::warn(name, format!("{} cannot be read", path.display()), fix),
        }
    })
}

pub fn path_shadow(first: Option<&Path>, exe: Option<&Path>) -> Check {
    match (first, exe) {
        (_, None) => Check::skip("PATH", "the path of this program is unknown"),
        (None, Some(_)) => Check::ok("PATH", "no lobstah on PATH".to_owned()),
        (Some(f), Some(e)) if f == e => Check::ok("PATH", format!("first lobstah on PATH is {}", e.display())),
        (Some(f), Some(e)) => Check::warn(
            "PATH",
            format!("the first lobstah on PATH is {}, this binary is {}", f.display(), e.display()),
            format!("put {} first on PATH, or remove {}", e.parent().unwrap_or(e).display(), f.display()),
        ),
    }
}

pub fn telegram() -> Check {
    Check::skip("telegram", "not built in this version yet")
}

#[cfg(test)]
mod tests;
