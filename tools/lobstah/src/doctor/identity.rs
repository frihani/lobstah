//! The `doctor` identity checks (PARITY C6.5 items 1 to 4): isolation, the injected snapshot, its budget and its files.
//!
//! They print names, sizes and counts. They never print the content of an identity or memory file.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use lobstah_core::agent::{self, Request, Session, Snapshot};
use lobstah_core::config::Agent;

use crate::agent_files;
use crate::doctor_checks::{Check, Status};
use crate::doctor_facts::Facts;
use crate::folders;
use crate::hook_permission::start as hook_start;

const ISOLATION: &str = "identity isolation";
const IDENTITY: &str = "agent identity";
const BUDGET: &str = "identity budget";
const FILES: &str = "identity files";

/// Files that a plain `claude` would read as its own identity.
const PERSONA_FILES: [&str; 4] = ["SOUL.md", "IDENTITY.md", "USER.md", "MEMORY.md"];

/// What the checks need, read once.
#[derive(Debug, Default)]
pub struct Input {
    pub on: bool,
    /// Persona files found outside the agent workspace, sorted.
    pub found: Vec<String>,
    /// The agent workspace folder, for the messages.
    pub root: String,
    pub total_max: i64,
    pub snapshot: Snapshot,
}

fn make(name: &'static str, status: Status, detail: String) -> Check {
    Check { name, status, detail, fix: None }
}

fn isolation(i: &Input) -> Check {
    if i.found.is_empty() {
        return make(ISOLATION, Status::Ok, "no persona file is where a plain `claude` would find it".to_owned());
    }
    let list = i.found.join("\n      ");
    let detail = format!(
        "a plain `claude` started in that directory would read these and inherit an identity meant only for \
         managed sessions:\n      {list}\n      Move them under {}.",
        i.root
    );
    make(ISOLATION, Status::Warn, detail)
}

/// The identity checks in report order. Isolation is left out when the identity is off.
pub fn checks(i: &Input) -> Vec<Check> {
    if !i.on {
        let off = "off; managed sessions get task tracking and no persona";
        return vec![make(IDENTITY, Status::Skip, off.to_owned())];
    }
    let mut out = vec![isolation(i)]; // no-mut: the later checks are appended
    if i.snapshot.text.is_empty() {
        out.push(make(IDENTITY, Status::Warn, format!("nothing to inject. Run `lobstah setup` to seed {}", i.root)));
        return out;
    }
    let total = i.snapshot.text.chars().count();
    out.push(make(IDENTITY, Status::Ok, format!("{total} of {} characters per session", i.total_max)));
    let cut: Vec<String> = i
        .snapshot
        .files
        .iter()
        .filter(|f| f.truncated)
        .map(|f| format!("{} ({} of {})", f.name, f.injected, f.raw))
        .collect();
    if !cut.is_empty() {
        let tail = ". Move detail into memory/ or archive/, which are read on demand.";
        out.push(make(BUDGET, Status::Warn, format!("shortened: {}{tail}", cut.join(", "))));
    }
    let missing: Vec<&str> =
        i.snapshot.files.iter().filter(|f| !f.truncated && f.missing).map(|f| f.name.as_str()).collect();
    if !missing.is_empty() {
        out.push(make(FILES, Status::Warn, format!("not present: {}", missing.join(", "))));
    }
    out
}

fn persona_files(tasks_root: Option<&Path>) -> Vec<String> {
    // no-mut: sorted in place below
    let mut found: Vec<String> = tasks_root
        .into_iter()
        .flat_map(|root| PERSONA_FILES.iter().map(move |n| root.join(n)))
        .filter(|p| p.exists())
        .map(|p| p.display().to_string())
        .collect(); // no-mut: sorted below
    found.sort();
    found
}

fn snapshot_of(agent: &Agent, root: &Path, tz: Option<&str>) -> Snapshot {
    let days = hook_start::local_days(hook_start::local_now(tz), agent.daily_memory_days);
    let files = agent_files::read_files(agent, root, &days);
    let root_text = root.to_string_lossy();
    agent::render(&Request {
        config: agent,
        root: &root_text,
        root_is_dir: root.is_dir(),
        session: Session::default(),
        days: &days,
        files: &files,
    })
}

/// Reads the config, the persona files and the workspace files. Nothing is written.
pub fn gather(f: &Facts, lookup: impl Fn(&str) -> Option<OsString>) -> Input {
    let text = |name: &str| lookup(name).and_then(|v| v.into_string().ok());
    let config_dir = f.dirs.as_ref().ok().map(|d| d.config.clone());
    let agent = config_dir.as_deref().and_then(hook_start::read_config).unwrap_or_default();
    let on = hook_start::identity_on(&agent, text("LOBSTAH_AGENT_IDENTITY").as_deref());
    let home = text("HOME");
    let root: Option<PathBuf> = config_dir.as_deref().and_then(|c| {
        agent_files::workspace_root(&agent, text(agent_files::WORKSPACE_ENV).as_deref(), home.as_deref(), c)
    });
    let tasks = f
        .config
        .doc
        .text
        .as_deref()
        .and_then(|t| folders::resolve(t, home.as_deref()).ok().flatten())
        .map(|r| PathBuf::from(r.root));
    let snapshot = match (&root, on) {
        (Some(r), true) => snapshot_of(&agent, r, text("TZ").as_deref()),
        _ => Snapshot::default(),
    };
    Input {
        on,
        found: if on { persona_files(tasks.as_deref()) } else { Vec::new() },
        root: root.map_or_else(|| "the agent workspace".to_owned(), |r| r.display().to_string()),
        total_max: agent.bootstrap_total_max_chars,
        snapshot,
    }
}

#[cfg(test)]
mod tests;
