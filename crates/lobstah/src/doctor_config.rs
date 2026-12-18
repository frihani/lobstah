//! The `config` check: can `config.yaml` be read, and is the tasks root a folder. Read-only.

use std::path::PathBuf;

use crate::doctor_checks::Check;
use crate::doctor_facts::{Doc, Node, stat};
use crate::folders::{self, FILE_NAME};
use crate::paths::Dirs;

/// What was read. The text is checked and never printed.
#[derive(Clone, Debug)]
pub struct Fact {
    pub path: Option<PathBuf>,
    pub doc: Doc,
    pub home: Option<String>,
    pub root: Node,
}

impl Fact {
    /// The fact when the config dir is unknown.
    pub const fn unknown() -> Self {
        Self { path: None, doc: Doc { node: Node::Missing, text: None }, home: None, root: Node::Missing }
    }
}

/// Reads the file and stats the tasks root it names. Nothing is created.
pub fn gather(dirs: &Result<Dirs, String>, home: Option<&str>) -> Fact {
    let Ok(dirs) = dirs else { return Fact::unknown() };
    let path = dirs.config.join(FILE_NAME);
    let node = stat(&path);
    let text = if matches!(node, Node::File { .. }) { folders::read_bounded(&path).ok() } else { None };
    let root = text
        .as_deref()
        .and_then(|t| folders::resolve(t, home).ok().flatten())
        .map_or(Node::Missing, |r| stat(std::path::Path::new(&r.root)));
    Fact { path: Some(path), doc: Doc { node, text }, home: home.map(str::to_owned), root }
}

const NAME: &str = "config";

/// True when `tasks.archive_dir` is set and does not start with `{tasks}/`.
fn outside_archive(text: &str) -> bool {
    lobstah_core::config::parse(text).ok().and_then(|c| c.archive_dir).is_some_and(|d| !d.starts_with("{tasks}/"))
}

pub fn check(f: &Fact) -> Check {
    let Some(path) = &f.path else { return Check::skip(NAME, "the config dir is unknown") };
    let fix = format!("fix {} or remove the key; folder features stay off until then", path.display());
    match (&f.doc.node, &f.doc.text) {
        (Node::Missing, _) => Check::skip(NAME, &format!("no {FILE_NAME}, folder features are off")),
        (Node::File { .. }, Some(text)) => match folders::resolve(text, f.home.as_deref()) {
            Err(reason) => Check::warn(NAME, reason, fix),
            Ok(None) => Check::skip(NAME, "no workspace.tasks, folder features are off"),
            Ok(Some(r)) => match f.root {
                Node::Dir { .. } if outside_archive(text) => Check::warn(
                    NAME,
                    "tasks.archive_dir is not inside the tasks root: archived folders stay where they are".to_owned(),
                    "start tasks.archive_dir with {tasks}/".to_owned(),
                ),
                Node::Dir { .. } => {
                    Check::ok(NAME, format!("tasks root {}; the daemon reads the file at start", r.root))
                }
                Node::Missing => Check::warn(
                    NAME,
                    format!("workspace.tasks: {} does not exist", r.root),
                    "create the folder or change workspace.tasks".to_owned(),
                ),
                _ => Check::warn(
                    NAME,
                    format!("workspace.tasks: {} is not a folder", r.root),
                    "change workspace.tasks to a folder".to_owned(),
                ),
            },
        },
        _ => Check::warn(NAME, format!("{FILE_NAME} cannot be read as text, or is too large"), fix),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor_checks::Status;

    fn fact(text: Option<&str>, root: Node) -> Fact {
        let node = if text.is_some() { Node::File { mode: 0o600 } } else { Node::Missing };
        Fact { path: Some("/c/config.yaml".into()), doc: Doc { node, text: text.map(str::to_owned) }, home: None, root }
    }

    #[test]
    fn each_case_has_its_status() {
        let dir = Node::Dir { mode: 0o755 };
        assert_eq!(check(&Fact::unknown()).status, Status::Skip);
        assert_eq!(check(&fact(None, Node::Missing)).status, Status::Skip);
        assert_eq!(check(&fact(Some("a: 1\n"), Node::Missing)).status, Status::Skip);
        assert_eq!(check(&fact(Some("workspace:\n  tasks: /t\n"), dir)).status, Status::Ok);
        assert_eq!(check(&fact(Some("workspace:\n  tasks: /t\n"), Node::Missing)).status, Status::Warn);
        assert_eq!(check(&fact(Some("workspace:\n  tasks: /t\n"), Node::File { mode: 0o644 })).status, Status::Warn);
        assert_eq!(check(&fact(Some("workspace:\n  tasks: '/t\n"), Node::Missing)).status, Status::Warn);
    }

    #[test]
    fn a_warning_names_the_key_and_line_and_has_a_fix() {
        let c = check(&fact(Some("workspace:\n  task_directory: '{x}'\n"), Node::Missing));
        assert!(c.detail.contains("workspace.task_directory at line 2"), "{}", c.detail);
        assert!(c.fix.is_some());
    }
}
