//! Moves a task's own folder on archive and reopen, and renames it after a rename of a done task.
//!
//! The lifecycle change is always saved first. A folder problem is logged and never fails the change.
//! The moves go through [`FolderDisk::move_dir`]. Nothing here deletes or copies.

use crate::keep::Probe;
use crate::moveplan::{Facts, Spot, Verdict, archive_parts, archived_spot, decide, spot};
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::task::Lifecycle;
use lobstah_core::{folder, naming, taskmd};

/// Whether `move_dir` makes the missing target parents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parents {
    /// Every target part must exist as a real directory.
    Existing,
    /// A missing target part is made, one level at a time, inside the root.
    Create,
}

/// One folder move, in names below the tasks root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveReq {
    pub root: String,
    /// The parts between the root and the source folder.
    pub from: Vec<String>,
    pub name: String,
    /// The parts between the root and the target folder.
    pub to: Vec<String>,
    pub to_name: String,
    pub parents: Parents,
}

/// Why a move did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveFail {
    /// The source is not there.
    Missing,
    /// The source failed a guard: not a real directory, `task.md` is not this task's or has another status.
    Source,
    Root,
    /// A target part is not a real directory, or cannot be made.
    Parent,
    /// The target exists.
    Clash,
    /// The source and the target are on different file systems. Nothing is copied.
    Cross,
    Io,
}

impl MoveFail {
    /// A fixed text for the log. It holds no path and no title.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Missing => "the folder is gone",
            Self::Source => {
                "the folder failed a guard (not a real folder, not this task, or its status is not open or done)"
            }
            Self::Root => "the tasks root is not usable",
            Self::Parent => "a target folder part is not a real directory",
            Self::Clash => "the target name is taken",
            Self::Cross => "the target is on another file system",
            Self::Io => "the move failed",
        }
    }
}

impl Tasks {
    /// What the daemon log gets. The task short id and a fixed reason only.
    fn note(&self, task: &TaskRecord, what: &str, why: &str) {
        if let Some(log) = self.folders.as_ref().and_then(|p| p.log.as_ref()) {
            log(&format!("task {}: folder {what} stays: {why}", task.short_id.as_str()));
        }
    }

    /// The stored path of the task, when it has one.
    fn stored_path(&self, task: &TaskRecord) -> Option<String> {
        self.store.task_paths().ok()?.into_iter().find(|(id, _)| *id == task.id).map(|(_, p)| p)
    }

    /// The guarded move. `Ok(true)` when the folder moved, `Ok(false)` when there is nothing to do.
    fn run_move(&self, task: &TaskRecord, req: &MoveReq, what: &str) -> bool {
        let Some(disk) = self.folders.as_ref().and_then(|p| p.disk.as_ref()) else { return false };
        let short = task.short_id.as_str();
        let verify = |text: &str| taskmd::is_task(text, short) && taskmd::movable_status(text);
        match disk.move_dir(req, &verify) {
            Ok(()) => true,
            Err(why) => {
                self.note(task, what, why.reason());
                false
            }
        }
    }

    /// After an archive: moves the folder into the archive dir and sets `Status: done`. The caller holds the lock.
    ///
    /// The archive dir uses the task creation time in UTC, as the Go original does.
    pub(crate) fn archive_folder(&self, task: &TaskRecord, now: &str) {
        let Some(plan) = &self.folders else { return };
        let path = self.stored_path(task);
        let parts = archive_parts(&plan.archive, &task.created_at);
        let at = path.as_deref().and_then(|p| spot(plan.root(), &plan.archive, p)).filter(|s| s.parent.is_empty());
        let facts = Facts {
            enabled: plan.moves.archive,
            has_path: path.is_some(),
            adopted: self.store.is_adopted(&task.id).unwrap_or(true),
            located: at.is_some(),
            parts_ok: parts.is_ok(),
        };
        match (decide(&facts), at, parts) {
            (Verdict::Go, Some(from), Ok(to)) => {
                let req = MoveReq {
                    root: plan.root().to_owned(),
                    from: Vec::new(),
                    to_name: from.name.clone(),
                    name: from.name,
                    to,
                    parents: Parents::Create,
                };
                if self.run_move(task, &req, "archive") {
                    self.after_move(task, &req, Some(now));
                }
            }
            (Verdict::Stay(why), ..) => self.note(task, "archive", why),
            (Verdict::Go, _, Err(why)) => self.note(task, "archive", why),
            _ => {}
        }
    }

    /// Stores the new path, then sets `Status: done` when `done_at` is given. A failure of the edit is dropped.
    fn after_move(&self, task: &TaskRecord, req: &MoveReq, done_at: Option<&str>) {
        let dir =
            std::iter::once(req.root.as_str()).chain(req.to.iter().map(String::as_str)).collect::<Vec<_>>().join("/");
        let path = format!("{dir}/{}", req.to_name);
        if self.store.set_task_path(&task.id, &path).is_err() {
            self.note(task, "record", "the new path could not be stored");
        }
        if let Some(now) = done_at {
            self.edit_task_md(task, &path, |text| taskmd::set_status(text, true, &taskmd::stamp(now)));
        }
    }

    /// Reads `task.md` in the folder, proves it, and replaces it with the edited text. Every failure is dropped.
    fn edit_task_md(&self, task: &TaskRecord, path: &str, edit: impl Fn(&str) -> Option<String>) {
        let Some(disk) = self.folders.as_ref().and_then(|p| p.disk.as_ref()) else { return };
        if disk.probe(path) != Ok(Probe::Dir) {
            return;
        }
        let Some(text) = disk.read_task_md(path).filter(|t| taskmd::is_task(t, task.short_id.as_str())) else { return };
        if let Some(next) = edit(&text) {
            let _ = disk.replace(&format!("{path}/task.md"), &next);
        }
    }

    /// After a reopen of an archived task: moves the folder from the archive dir back to the root.
    /// The caller holds the lock and sets `Status: open` after this returns.
    pub(crate) fn restore_folder(&self, task: &TaskRecord) {
        let Some(plan) = &self.folders else { return };
        if task.lifecycle != Lifecycle::Archived {
            return;
        }
        let path = self.stored_path(task);
        let at = path.as_deref().and_then(|p| archived_spot(plan.root(), &plan.archive, p));
        let facts = Facts {
            enabled: plan.moves.archive,
            has_path: path.is_some(),
            adopted: self.store.is_adopted(&task.id).unwrap_or(true),
            // A path that is not in the archive dir is simply not archived: nothing to restore.
            located: true,
            parts_ok: true,
        };
        match (decide(&facts), at) {
            (Verdict::Go, Some(from)) => {
                let req = MoveReq {
                    root: plan.root().to_owned(),
                    from: from.parent,
                    to_name: from.name.clone(),
                    name: from.name,
                    to: Vec::new(),
                    parents: Parents::Existing,
                };
                if self.run_move(task, &req, "restore") {
                    self.after_move(task, &req, None);
                }
            }
            (Verdict::Stay(why), _) => self.note(task, "restore", why),
            _ => {}
        }
    }

    /// After a rename of a done or archived task: renames the folder in place and updates the `# title` line.
    ///
    /// The new name is the `workspace.task_directory` template with the creation time and the slug of the new
    /// title. The stored slug does not change. The caller holds the lock.
    pub(crate) fn rename_folder_of(&self, task: &TaskRecord, title: &str) {
        let Some(plan) = &self.folders else { return };
        if !matches!(task.lifecycle, Lifecycle::Done | Lifecycle::Archived) {
            return;
        }
        let path = self.stored_path(task);
        let at = path.as_deref().and_then(|p| spot(plan.root(), &plan.archive, p));
        let new_name = folder::render(&plan.template, &task.created_at, &naming::slug(title, task.short_id.as_str()));
        let facts = Facts {
            enabled: plan.moves.rename,
            has_path: path.is_some(),
            adopted: self.store.is_adopted(&task.id).unwrap_or(true),
            located: at.is_some(),
            parts_ok: new_name.is_ok(),
        };
        match (decide(&facts), at, new_name, path) {
            (Verdict::Go, Some(Spot { name, .. }), Ok(to_name), Some(path)) if to_name == name => {
                self.edit_task_md(task, &path, |text| taskmd::set_title(text, title));
            }
            (Verdict::Go, Some(Spot { parent, name }), Ok(to_name), _) => {
                let req = MoveReq {
                    root: plan.root().to_owned(),
                    from: parent.clone(),
                    name,
                    to: parent,
                    to_name,
                    parents: Parents::Existing,
                };
                if self.run_move(task, &req, "rename") {
                    self.store_renamed(task, &req, title);
                }
            }
            (Verdict::Stay(why), ..) => self.note(task, "rename", why),
            _ => {}
        }
    }

    fn store_renamed(&self, task: &TaskRecord, req: &MoveReq, title: &str) {
        let dir =
            std::iter::once(req.root.as_str()).chain(req.to.iter().map(String::as_str)).collect::<Vec<_>>().join("/");
        let path = format!("{dir}/{}", req.to_name);
        if self.store.set_task_path(&task.id, &path).is_err() {
            self.note(task, "record", "the new path could not be stored");
        }
        self.edit_task_md(task, &path, |text| taskmd::set_title(text, title));
    }
}
