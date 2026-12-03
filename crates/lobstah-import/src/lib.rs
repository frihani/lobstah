//! The one-time import of an original lobstah database: plan in memory, then print or apply.

mod error;
#[cfg(test)]
mod fixture;
mod map;
mod plan;
mod source;
mod time;

use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use lobstah_database::{Imported, SqliteStore};
use lobstah_tasks::{AppError, TaskRecord, TaskStore};
use lobstah_tmux::TmuxClient;

pub use error::{ImportError, SourceFault};
pub use map::{Facts, GoRuntime, GoSession, GoTask, Skip, map_task, pick_runtime, pick_session};
pub use plan::{OnInvalid, Plan};

const DB_NAME: &str = "state.db";

/// Apply the import or only report what it would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Apply,
    DryRun,
}

pub struct Options {
    /// The original database file.
    pub from: PathBuf,
    /// The target state directory. The import writes `state.db` here.
    pub state_dir: PathBuf,
    /// The tmux socket name, for the error text.
    pub socket: String,
    pub mode: Mode,
    pub on_invalid: OnInvalid,
}

/// Tells whether any tmux session exists on the lobstah socket.
pub trait Probe {
    /// # Errors
    ///
    /// Fails when tmux gives an answer other than "no server".
    fn any_session(&self) -> Result<bool, AppError>;
}

impl Probe for TmuxClient {
    fn any_session(&self) -> Result<bool, AppError> {
        TmuxClient::any_session(self)
    }
}

/// What an import did, or would do.
#[derive(Debug)]
pub struct Report {
    pub mode: Mode,
    pub tasks: usize,
    /// Row count per `import_go_` table.
    pub tables: Vec<(String, usize)>,
    pub skipped: Vec<String>,
    /// The tmux socket name that was checked.
    pub socket: String,
    /// One line per task that the Rust daemon may refuse at resume.
    pub warnings: Vec<String>,
}

/// The reasons the Rust daemon will refuse to resume this task, or its cwd is gone.
fn warning(t: &TaskRecord) -> Option<String> {
    let mut why = Vec::new(); // no-mut: collects the reasons
    if t.cwd.contains('#') {
        why.push("the cwd contains #, which the daemon refuses at resume");
    }
    if t.launch_args.iter().any(|a| a.contains('#')) {
        why.push("a launch argument contains #, which the daemon refuses at resume");
    }
    if !Path::new(&t.cwd).exists() {
        why.push("the cwd does not exist");
    }
    (!why.is_empty()).then(|| format!("warning: task {}: {}", t.id.as_str(), why.join("; ")))
}

impl Report {
    /// The output lines, one fact each.
    pub fn lines(&self) -> Vec<String> {
        let rows: usize = self.tables.iter().map(|(_, n)| n).sum();
        let skipped = self.skipped.iter().map(|s| format!("skipped task {s}"));
        match self.mode {
            Mode::Apply => skipped
                .chain([
                    format!("tasks imported: {}", self.tasks),
                    format!("history rows copied: {rows}"),
                    format!("tmux socket checked: {}", self.socket),
                ])
                .collect(),
            Mode::DryRun => std::iter::once(format!("tasks: {} rows", self.tasks))
                .chain(self.tables.iter().map(|(t, n)| format!("import_go_{t}: {n} rows")))
                .chain(skipped)
                .chain(self.warnings.iter().cloned())
                .chain([format!("tmux socket checked: {}", self.socket), "dry run: nothing was written".to_owned()])
                .collect(),
        }
    }
}

fn store_err(e: impl std::fmt::Display) -> ImportError {
    ImportError::Store(e.to_string())
}

fn check_empty(store: &SqliteStore, path: &Path) -> Result<(), ImportError> {
    let (count, tables) = store.import_state().map_err(store_err)?;
    if count > 0 {
        return Err(ImportError::HasTasks { count, path: path.to_path_buf() });
    }
    if tables > 0 {
        return Err(ImportError::HasImportTables { count: tables, path: path.to_path_buf() });
    }
    Ok(())
}

fn verify(store: &SqliteStore, plan: &Plan, tables: &[(String, usize)], path: &Path) -> Result<(), ImportError> {
    let bad = |reason: String| ImportError::Verify { path: path.to_path_buf(), reason };
    for (name, want) in tables {
        let got = store.history_count(name).map_err(store_err)?;
        if got != *want {
            return Err(bad(format!("import_go_{name} holds {got} rows, expected {want}")));
        }
    }
    let listed = store.list().map_err(store_err)?;
    let found = plan.tasks.iter().all(|t| listed.iter().any(|l| l == t));
    if listed.len() == plan.tasks.len() && found {
        Ok(())
    } else {
        Err(bad("the tasks read back through the store differ from the plan".to_owned()))
    }
}

/// Runs the import. Refusals are checked before any write to the target.
///
/// # Errors
///
/// Fails with an [`ImportError`] for each refusal, an invalid task without skip, any file or database
/// error, and a failed verification.
pub fn run(opts: &Options, probe: &dyn Probe) -> Result<Report, ImportError> {
    source::clear_stale(&opts.state_dir)?;
    let snap = source::read(&opts.from, &opts.state_dir)?;
    match probe.any_session() {
        Ok(false) => {}
        Ok(true) => return Err(ImportError::TmuxExists(opts.socket.clone())),
        Err(_) => return Err(ImportError::TmuxFault(opts.socket.clone())),
    }
    plan::check_working(&snap)?;
    let db_path = opts.state_dir.join(DB_NAME);
    if db_path.exists() {
        check_empty(&SqliteStore::open(&db_path).map_err(store_err)?, &db_path)?;
    }
    let plan = plan::build(&snap, opts.on_invalid)?;
    let tables: Vec<(String, usize)> = snap.history.iter().map(|h| (h.name.clone(), h.rows.len())).collect();
    let report = Report {
        mode: opts.mode,
        tasks: plan.tasks.len(),
        tables: tables.clone(),
        skipped: plan.skipped.iter().map(|(id, why)| format!("{id}: {why}")).collect(),
        socket: opts.socket.clone(),
        warnings: plan.tasks.iter().filter_map(warning).collect(),
    };
    if opts.mode == Mode::DryRun {
        return Ok(report);
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&opts.state_dir)
        .map_err(|e| ImportError::Io(e.to_string()))?;
    let store = SqliteStore::open(&db_path).map_err(store_err)?;
    check_empty(&store, &db_path)?;
    match store.import_all(&plan.tasks, &snap.history).map_err(store_err)? {
        Imported::Done => {}
        Imported::NotEmpty { tasks, .. } if tasks > 0 => {
            return Err(ImportError::HasTasks { count: tasks, path: db_path });
        }
        Imported::NotEmpty { tables, .. } => {
            return Err(ImportError::HasImportTables { count: tables, path: db_path });
        }
    }
    verify(&store, &plan, &tables, &db_path)?;
    Ok(report)
}

#[cfg(test)]
mod tests;
