//! The planned folder path of a task. A path is only planned and stored. Nothing is created on disk.

use crate::errors::AppError;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::folder;
use lobstah_core::ids::TaskId;

/// The default of `tasks.archive_dir`.
pub const DEFAULT_ARCHIVE: &str = "{tasks}/archive/{yyyy}";

/// Tells whether a path is already taken on disk. The daemon passes an `lstat` check.
/// An error other than "not found" is an `Err`: the path is not known to be free.
pub type Exists = Box<dyn Fn(&str) -> Result<bool, AppError> + Send + Sync>;

/// The daemon log line sink. It gets fixed reasons only, never a title or a path.
pub type Log = Box<dyn Fn(&str) + Send + Sync>;

/// Which folder moves are on: `tasks.archive_folder` and `tasks.rename_folder`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MoveCfg {
    pub archive: bool,
    pub rename: bool,
}

/// The tasks root and the name template, both checked before the plan is built.
pub struct FolderPlan {
    root: String,
    pub(crate) template: String,
    exists: Exists,
    pub(crate) moves: MoveCfg,
    pub(crate) log: Option<Log>,
    pub(crate) disk: Option<Box<dyn crate::keep::FolderDisk>>,
    pub(crate) always: bool,
    /// The `tasks.archive_dir` text, with the tokens `{tasks}`, `{yyyy}` and `{mm}`.
    pub(crate) archive: String,
}

impl FolderPlan {
    /// `root` is an absolute path without a trailing slash. `template` has passed [`folder::check_template`].
    pub fn new(root: String, template: String, exists: Exists) -> Self {
        Self {
            root,
            template,
            exists,
            moves: MoveCfg::default(),
            log: None,
            disk: None,
            always: false,
            archive: DEFAULT_ARCHIVE.to_owned(),
        }
    }

    /// Adds the disk port that `keep` writes through. `always` makes the folder at the first prompt.
    #[must_use]
    pub fn with_disk(self, disk: Box<dyn crate::keep::FolderDisk>, always: bool) -> Self {
        Self { disk: Some(disk), always, ..self }
    }

    /// Sets the `tasks.archive_dir` text. It only tells adoption where imported archived folders are.
    #[must_use]
    pub fn with_archive(self, archive: String) -> Self {
        Self { archive, ..self }
    }

    /// Turns the archive and rename moves on or off. Both are off until this is called.
    #[must_use]
    pub fn with_moves(self, moves: MoveCfg, log: Log) -> Self {
        Self { moves, log: Some(log), ..self }
    }

    pub(crate) fn root(&self) -> &str {
        &self.root
    }

    /// The path for a task, or `None` when the name does not render or the disk cannot be checked.
    ///
    /// A name another task or the disk already holds gets the short id added.
    pub(crate) fn path(&self, task: &TaskRecord, slug: &str, claimed: &[(TaskId, String)]) -> Option<String> {
        let name = folder::render(&self.template, &task.created_at, slug).ok()?;
        let taken = |path: &str| -> Option<bool> {
            if claimed.iter().any(|(id, p)| *id != task.id && p == path) {
                return Some(true);
            }
            (self.exists)(path).ok()
        };
        let plain = format!("{}/{name}", self.root);
        if !taken(&plain)? {
            return Some(plain);
        }
        Some(format!("{}/{}", self.root, folder::with_short_id(&name, task.short_id.as_str())?))
    }
}

impl Tasks {
    /// Every task that has a planned path, as (id, path).
    ///
    /// # Errors
    ///
    /// Fails with the store error.
    pub fn task_paths(&self) -> Result<Vec<(TaskId, String)>, AppError> {
        self.store.task_paths()
    }

    /// Plans and stores the folder path of a task that was just named. It does nothing without a plan.
    pub(crate) fn plan_folder(&self, task: &TaskRecord, slug: &str) -> Result<(), AppError> {
        let Some(plan) = &self.folders else { return Ok(()) };
        let Some(path) = plan.path(task, slug, &self.store.task_paths()?) else { return Ok(()) };
        self.store.set_task_path(&task.id, &path)
    }
}
