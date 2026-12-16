//! `keep`: make the task folder and its `task.md`, and keep the header of `task.md` current.
//!
//! Every disk effect goes through [`FolderDisk`]. Nothing here deletes, renames a folder or overwrites a file. The adapter has one delete: a stale `task.md.lobstah-tmp` in `replace`.

use crate::errors::AppError;
use crate::moveplan::archived_spot;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::{folder, taskmd};

/// What is on disk at a path, without following a symlink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    Missing,
    Dir,
    /// A file, a symlink or anything else.
    Other,
}

/// The disk port of the folder features. The daemon passes the `std::fs` adapter.
/// The only delete allowed behind this port is a stale regular `task.md.lobstah-tmp` beside `task.md`, inside `replace`.
pub trait FolderDisk: Send + Sync {
    /// True when `root` is absolute, exists as a directory (a symlink is followed) and is neither `/` nor the home directory.
    fn root_usable(&self, root: &str) -> bool;

    /// Looks at the path with `symlink_metadata`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when the answer is not "found" or "not found".
    fn probe(&self, path: &str) -> Result<Probe, AppError>;

    /// The text of `<folder>/task.md`, only when it is a regular file and not a symlink. Else `None`.
    fn read_task_md(&self, folder: &str) -> Option<String>;

    /// Creates exactly one directory, not recursive. It fails when the path exists.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`].
    fn make_dir(&self, path: &str) -> Result<(), AppError>;

    /// Creates the file with `create_new` and writes the text. It fails when the file exists.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`].
    fn write_new(&self, file: &str, text: &str) -> Result<(), AppError>;

    /// Replaces the text of an existing regular file through a temp file in the same folder and a rename.
    /// The file mode stays. A symlink or a missing file changes nothing.
    /// A stale regular `task.md.lobstah-tmp` beside `task.md` is removed once and the write retried.
    /// This is the only delete behind the port.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`].
    fn replace(&self, file: &str, text: &str) -> Result<(), AppError>;

    /// Moves one task folder with a single no-replace `rename(2)`, through directory handles opened from the root.
    ///
    /// Guards, all checked on handles, not on paths: the root is usable; every part is a valid name and a real
    /// directory (no symlink); the source is a real directory whose `task.md` is a regular file and passes `verify`;
    /// the target does not exist (no overwrite, no merge, no suffix). Missing target parts are made one level at a
    /// time with a non-recursive `mkdir` only for [`crate::Parents::Create`]. A cross-device move fails and copies nothing.
    ///
    /// # Errors
    ///
    /// The [`crate::MoveFail`] that says which guard stopped it. Nothing on disk changes except made parent folders.
    fn move_dir(&self, _req: &crate::MoveReq, _verify: &dyn Fn(&str) -> bool) -> Result<(), crate::MoveFail> {
        Err(crate::MoveFail::Io)
    }
}

/// What `keep_task` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub task: TaskRecord,
    pub path: String,
    /// True only when this call made the folder.
    pub created: bool,
}

const OFF: AppError = AppError::InvalidInput("task folders are off: fix the config check shown by `lobstah doctor`");
const ROOT: AppError =
    AppError::InvalidInput("the tasks root must be an existing directory, and not the home directory or /");

/// The folder name when `path` is exactly `<root>/<name>` and the name passes the name check.
pub(crate) fn direct_child<'a>(root: &str, path: &'a str) -> Option<&'a str> {
    let name = path.strip_prefix(root)?.strip_prefix('/')?;
    (!name.contains('/') && folder::check_name(name).is_ok()).then_some(name)
}

const ARCHIVED: AppError =
    AppError::InvalidInput("the task is archived and its folder is in the archive: reopen the task first");

const IN_ARCHIVE: AppError = AppError::InvalidInput(
    "the folder of the task is still in the archive: move it back by hand, no second folder is made",
);

const GONE: AppError = AppError::InvalidInput(
    "the folder this task kept from the Go original is gone, so keep makes no new folder: restore it or rename the task",
);

/// The adopted folder, reported as is. It is never written. A missing folder is an error, not a new plan:
/// a new folder would split the task from the folder of its imported history.
fn adopted_folder(
    disk: &dyn FolderDisk,
    claimed: &[(lobstah_core::ids::TaskId, String)],
    id: &lobstah_core::ids::TaskId,
) -> Result<(String, bool), AppError> {
    let path = claimed.iter().find(|(i, _)| i == id).map(|(_, p)| p.clone()).ok_or(GONE)?;
    match disk.probe(&path)? {
        Probe::Dir => Ok((path, false)),
        _ => Err(GONE),
    }
}

enum Spot {
    Make,
    Mine,
    Foreign,
}

impl Tasks {
    /// Makes the folder and `task.md` of a task, or reports the ones it already has.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] when folders are off, the root is not usable or the name is taken,
    /// with [`AppError::Runtime`] on a disk error, or with the lookup or store error.
    pub fn keep_task(&self, selector: &str) -> Result<Kept, AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        let (path, created) = self.ensure_folder(&task)?;
        Ok(Kept { task, path, created })
    }

    /// With `create_folder: always`, makes the folder at the first prompt. A failure is dropped.
    pub(crate) fn make_folder_if_always(&self, task: &TaskRecord) {
        if self.folders.as_ref().is_some_and(|p| p.always) {
            let _ = self.ensure_folder(task);
        }
    }

    /// The caller holds the lock. Returns the folder path and whether this call made it.
    fn ensure_folder(&self, task: &TaskRecord) -> Result<(String, bool), AppError> {
        let plan = self.folders.as_ref().ok_or(OFF)?;
        let disk = plan.disk.as_ref().ok_or(OFF)?;
        let root = plan.root();
        if !disk.root_usable(root) {
            return Err(ROOT);
        }
        let claimed = self.store.task_paths()?;
        if self.store.is_adopted(&task.id)? {
            return adopted_folder(disk.as_ref(), &claimed, &task.id);
        }
        let stored = claimed.iter().find(|(id, _)| *id == task.id).map(|(_, p)| p.clone());
        let archived = task.lifecycle == lobstah_core::task::Lifecycle::Archived;
        let in_archive = |p: &str| {
            direct_child(root, p).is_none()
                && (archived || archived_spot(root, &plan.archive, p).is_some())
                && disk.probe(p) == Ok(Probe::Dir)
        };
        if stored.as_deref().is_some_and(in_archive) {
            return Err(if archived { ARCHIVED } else { IN_ARCHIVE });
        }
        // A stored path outside the current root, or with a bad name, is planned again under the current root.
        let (first, name) = match stored.as_deref().and_then(|p| direct_child(root, p).map(|n| (p, n))) {
            Some((p, n)) => (p.to_owned(), n.to_owned()),
            None => {
                let p = plan
                    .path(task, &task.slug, &claimed)
                    .ok_or(AppError::InvalidInput("no folder name can be planned"))?;
                let n =
                    direct_child(root, &p).ok_or(AppError::InvalidInput("no folder name can be planned"))?.to_owned();
                (p, n)
            }
        };
        let short = task.short_id.as_str();
        let spot = |p: &str| -> Result<Spot, AppError> {
            Ok(match disk.probe(p)? {
                Probe::Missing => Spot::Make,
                Probe::Dir if disk.read_task_md(p).is_some_and(|t| taskmd::is_task(&t, short)) => Spot::Mine,
                _ => Spot::Foreign,
            })
        };
        let (path, found) = match spot(&first)? {
            Spot::Foreign => {
                let alt =
                    folder::with_short_id(&name, short).ok_or(AppError::InvalidInput("the folder name is taken"))?;
                let alt_path = format!("{root}/{alt}");
                match spot(&alt_path)? {
                    Spot::Foreign => {
                        return Err(AppError::InvalidInput(
                            "the folder name and the name with the task id are both taken",
                        ));
                    }
                    other => (alt_path, other),
                }
            }
            other => (first, other),
        };
        if stored.as_deref() != Some(path.as_str()) {
            self.store.set_task_path(&task.id, &path)?;
        }
        if matches!(found, Spot::Mine) {
            return Ok((path, false));
        }
        disk.make_dir(&path)?;
        let prompt = self.store.first_prompt(&task.id).unwrap_or_default();
        let origin = if task.origin.eq_ignore_ascii_case("telegram") { "Telegram" } else { "Desktop" };
        let text = taskmd::render(&task.title, &task.created_at, origin, short, &prompt);
        // The directory stays when this write fails: nothing is deleted.
        disk.write_new(&format!("{path}/task.md"), &text)?;
        Ok((path, true))
    }

    /// Sets `Status:` in the task's own `task.md` header, and `Completed:` for done. Every failure is dropped.
    pub(crate) fn mark_file(&self, task: &TaskRecord, done: bool, now: &str) {
        let _ = self.try_mark(task, done, now);
    }

    fn try_mark(&self, task: &TaskRecord, done: bool, now: &str) -> Option<()> {
        let plan = self.folders.as_ref()?;
        let disk = plan.disk.as_ref()?;
        // A folder adopted from an imported database keeps its header. Nothing here edits it.
        if self.store.is_adopted(&task.id).ok()? {
            return None;
        }
        let path = self.store.task_paths().ok()?.into_iter().find(|(id, _)| *id == task.id)?.1;
        direct_child(plan.root(), &path)?;
        if !disk.root_usable(plan.root()) || disk.probe(&path).ok()? != Probe::Dir {
            return None;
        }
        let text = disk.read_task_md(&path)?;
        let next = taskmd::set_status(&text, done, &taskmd::stamp(now))
            .filter(|_| taskmd::is_task(&text, task.short_id.as_str()))?;
        disk.replace(&format!("{path}/task.md"), &next).ok()
    }
}
