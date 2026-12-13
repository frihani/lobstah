//! The session-start snapshot (SPEC 21): who the agent is and what it remembers.
//!
//! This is the pure half of the Go `internal/agent` package. The caller reads the files and passes
//! their text in. Nothing here touches the disk or the clock.

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::config::Agent;

mod texts;
pub use texts::{BEGIN_MARKER, END_MARKER, LOBSTAH_SECTION, RUNTIME_PREAMBLE};

#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod tests;

/// The facts about this run. An empty text means unknown and prints nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Session<'a> {
    pub task_title: &'a str,
    pub task_folder: &'a str,
    /// The surface the task started from.
    pub origin: &'a str,
    pub version: &'a str,
}

/// One workspace file the caller must read. `name` is relative to the root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub name: String,
    /// The most characters the file may add. The total budget may cut it further.
    pub limit: usize,
}

/// What one file added, so `doctor` can show where the budget went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileAccount {
    pub name: String,
    pub raw: usize,
    pub injected: usize,
    pub truncated: bool,
    pub missing: bool,
}

/// The block and an account of what went into it. An empty `text` means nothing to inject.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub text: String,
    pub files: Vec<FileAccount>,
}

/// Everything `render` needs. `files` holds `(name, text)` pairs; a file that was not found is absent.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub config: &'a Agent,
    /// The workspace root, as the caller resolved it. Empty renders nothing.
    pub root: &'a str,
    pub root_is_dir: bool,
    pub session: Session<'a>,
    /// Local day stamps `YYYY-MM-DD`, today first. Only the first `daily_memory_days` count.
    pub days: &'a [String],
    pub files: &'a [(String, String)],
}

struct Section {
    heading: &'static str,
    file: &'static str,
    required: bool,
    user: bool,
}

/// The stable files, in the order they are injected.
const BOOTSTRAP: [Section; 4] = [
    Section { heading: "Identity", file: "IDENTITY.md", required: true, user: false },
    Section { heading: "Persona", file: "SOUL.md", required: true, user: false },
    Section { heading: "User", file: "USER.md", required: false, user: true },
    Section { heading: "Workspace conventions", file: "AGENTS.md", required: true, user: false },
];

const MEMORY_FILE: &str = "MEMORY.md";

fn cap(value: i64) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// The per-file limit, as in the Go `Load`: a positive user cap below the general one wins for `USER.md`.
fn limit_for(config: &Agent, user: bool) -> usize {
    let general = cap(config.bootstrap_max_chars);
    let user_cap = cap(config.user_max_chars);
    if user && user_cap > 0 && user_cap < general { user_cap } else { general }
}

fn daily_name(day: &str) -> String {
    format!("memory/{day}.md")
}

fn day_list<'a>(config: &Agent, days: &'a [String]) -> &'a [String] {
    days.get(..cap(config.daily_memory_days).min(days.len())).unwrap_or(&[])
}

/// The files to read, in the order the snapshot spends its budget.
#[must_use]
pub fn wanted(config: &Agent, days: &[String]) -> Vec<Wanted> {
    let stable = BOOTSTRAP.iter().map(|s| (s.file.to_owned(), limit_for(config, s.user)));
    let memory = config.long_term_memory.then(|| (MEMORY_FILE.to_owned(), limit_for(config, false)));
    let daily = day_list(config, days).iter().map(|d| (daily_name(d), limit_for(config, false)));
    stable.chain(memory).chain(daily).map(|(name, limit)| Wanted { name, limit }).collect()
}

fn join(root: &str, name: &str) -> String {
    format!("{}/{name}", root.trim_end_matches('/'))
}

/// One file within both budgets. Returns the body and the account. `budget` is what is left of the total.
fn take(files: &[(String, String)], name: &str, per_file: usize, budget: usize) -> (String, FileAccount) {
    let gone = FileAccount { name: name.to_owned(), raw: 0, injected: 0, truncated: false, missing: true };
    let Some((_, text)) = files.iter().find(|(n, _)| n == name) else { return (String::new(), gone) };
    let body = text.trim();
    let raw = body.chars().count();
    if body.is_empty() {
        return (String::new(), gone);
    }
    let limit = per_file.min(budget);
    let account = FileAccount { name: name.to_owned(), raw, injected: 0, truncated: false, missing: false };
    if limit == 0 {
        return (String::new(), FileAccount { truncated: true, ..account });
    }
    let cut = body.char_indices().nth(limit).map_or(body, |(i, _)| body.get(..i).unwrap_or(body));
    let injected = cut.chars().count();
    (cut.to_owned(), FileAccount { injected, truncated: raw > limit, ..account })
}

fn runtime(s: &Session<'_>) -> String {
    let facts: Vec<String> = [
        ("Task: ", s.task_title),
        ("Task folder: ", s.task_folder),
        ("Started from: ", s.origin),
        ("Lobstah ", s.version),
    ]
    .iter()
    .filter(|(_, v)| !v.is_empty())
    .map(|(label, v)| format!("{label}{v}"))
    .collect();
    if facts.is_empty() { RUNTIME_PREAMBLE.to_owned() } else { format!("{RUNTIME_PREAMBLE}\n\n{}", facts.join("\n")) }
}

fn notice(files: &[FileAccount], root: &str) -> Option<String> {
    let mut cut: Vec<String> = files.iter().filter(|f| f.truncated).map(|f| join(root, &f.name)).collect(); // no-mut: sorted in place
    if cut.is_empty() {
        return None;
    }
    cut.sort();
    Some(format!(
        "## Truncated\nThese files did not fit and were shortened. Read them directly when you need the rest:\n{}",
        cut.join("\n")
    ))
}

/// One step of the walk: the text so far, the accounts and the budget left.
struct Walk {
    text: String,
    files: Vec<FileAccount>,
    budget: usize,
}

fn spend(walk: Walk, req: &Request<'_>, sec: &Section) -> Walk {
    let (body, f) = take(req.files, sec.file, limit_for(req.config, sec.user), walk.budget);
    let budget = walk.budget.saturating_sub(f.injected);
    let text = if !body.is_empty() {
        format!("{}\n## {}\n{body}\n", walk.text, sec.heading)
    } else if sec.required && f.missing {
        format!("{}\n## {}\n({} is missing from {})\n", walk.text, sec.heading, sec.file, req.root)
    } else {
        walk.text
    };
    Walk { text, files: walk.files.into_iter().chain([f]).collect(), budget }
}

fn daily(walk: Walk, req: &Request<'_>) -> Walk {
    let per_file = limit_for(req.config, false);
    let (parts, files, budget) = day_list(req.config, req.days).iter().fold(
        (Vec::<String>::new(), walk.files, walk.budget),
        |(parts, files, budget), day| {
            let (body, f) = take(req.files, &daily_name(day), per_file, budget);
            if f.missing {
                return (parts, files, budget);
            }
            let left = budget.saturating_sub(f.injected);
            let parts =
                if body.is_empty() { parts } else { parts.into_iter().chain([format!("### {day}\n{body}")]).collect() };
            (parts, files.into_iter().chain([f]).collect(), left)
        },
    );
    let text = if parts.is_empty() {
        walk.text
    } else {
        format!("{}\n## Recent daily memory\n{}\n", walk.text, parts.join("\n\n"))
    };
    Walk { text, files, budget }
}

/// Builds the snapshot. An empty root, or a root that is not a folder, gives no text.
#[must_use]
pub fn render(req: &Request<'_>) -> Snapshot {
    if req.root.is_empty() {
        return Snapshot::default();
    }
    let head = format!("{BEGIN_MARKER}\n{}\n\n{LOBSTAH_SECTION}\n", runtime(&req.session));
    let start = Walk { text: head, files: Vec::new(), budget: cap(req.config.bootstrap_total_max_chars) };
    let memory = Section { heading: "Long-term memory", file: MEMORY_FILE, required: false, user: false };
    let stable = BOOTSTRAP.iter().fold(start, |w, s| spend(w, req, s));
    let walk = if req.config.long_term_memory { spend(stable, req, &memory) } else { stable };
    let walk = daily(walk, req);
    let text = match notice(&walk.files, req.root) {
        Some(n) => format!("{}\n{n}\n{END_MARKER}", walk.text),
        None => format!("{}{END_MARKER}", walk.text),
    };
    if req.root_is_dir {
        Snapshot { text, files: walk.files }
    } else {
        Snapshot { text: String::new(), files: walk.files }
    }
}
