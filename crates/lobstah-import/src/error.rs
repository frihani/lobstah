//! Why an import is refused or fails. The text is printed after `lobstah: `.

use std::fmt;
use std::path::PathBuf;

use crate::map::Skip;

/// What is wrong with the source file.
#[derive(Debug)]
pub enum SourceFault {
    Missing,
    NotSqlite,
    NotOriginal,
    Unreadable(String),
    Changed,
}

#[derive(Debug)]
pub enum ImportError {
    Source { path: PathBuf, fault: SourceFault },
    TmuxExists(String),
    TmuxFault(String),
    Working(String),
    HasTasks { count: usize, path: PathBuf },
    HasImportTables { count: usize, path: PathBuf },
    Invalid { id: String, skip: Skip },
    Io(String),
    Store(String),
    Verify { path: PathBuf, reason: String },
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source { path, fault } => {
                let p = path.display();
                match fault {
                    SourceFault::Missing => write!(f, "source {p}: no such file"),
                    SourceFault::NotSqlite => write!(f, "source {p}: not an SQLite database"),
                    SourceFault::NotOriginal => write!(f, "source {p}: not an original lobstah database"),
                    SourceFault::Unreadable(e) => write!(f, "source {p}: {e}"),
                    SourceFault::Changed => write!(f, "source {p}: changed while it was read"),
                }
            }
            Self::TmuxExists(socket) => {
                write!(f, "a tmux session exists on socket {socket}; end it before the import")
            }
            Self::TmuxFault(socket) => write!(f, "cannot check the tmux sessions on socket {socket}"),
            Self::Working(id) => write!(f, "task {id} has a working turn; stop the work before the import"),
            Self::HasTasks { count, path } => {
                write!(f, "target already holds tasks ({count}): {}", path.display())
            }
            Self::HasImportTables { count, path } => {
                write!(f, "target already holds import tables ({count}): {}", path.display())
            }
            Self::Invalid { id, skip } => write!(f, "task {id} is invalid: {skip}; use --skip-invalid to skip it"),
            Self::Io(e) => write!(f, "file error: {e}"),
            Self::Store(e) => write!(f, "target database: {e}"),
            Self::Verify { path, reason } => {
                write!(f, "the import is committed in {}; verification failed: {reason}", path.display())
            }
        }
    }
}

impl std::error::Error for ImportError {}
