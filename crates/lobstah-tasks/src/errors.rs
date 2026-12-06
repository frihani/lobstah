//! The error every use case returns.

use std::fmt;

/// Why a use case failed. Surfaces map each variant to their own error form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppError {
    /// No task matches the selector.
    NotFound,
    /// More than one task matches the selector.
    Ambiguous,
    /// The input is not acceptable. The text says why.
    InvalidInput(&'static str),
    /// The store cannot be used.
    Storage,
    /// The task is in a state that does not allow the action.
    InvalidTransition,
    /// The terminal session could not be started or checked.
    Runtime,
    /// Claude is working. The action needs `Force::Yes`.
    Working,
    /// The task is done or archived. Reopen it first.
    TaskDone,
    /// The task was interrupted mid-turn and needs confirmation.
    RecoveryRequired,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("no task matches the selector"),
            Self::Ambiguous => f.write_str("more than one task matches the selector"),
            Self::InvalidInput(why) => f.write_str(why),
            Self::Storage => f.write_str("the task store is unavailable"),
            Self::InvalidTransition => f.write_str("the task state does not allow this action"),
            Self::Runtime => f.write_str("the terminal session failed"),
            Self::Working => f.write_str("Claude is still working on this task. Run again with --force to stop it"),
            Self::TaskDone => f.write_str("the task is done or archived. Reopen it first"),
            Self::RecoveryRequired => {
                f.write_str("Claude was working when this task was interrupted. It needs recovery first")
            }
        }
    }
}

impl std::error::Error for AppError {}

/// Why a text paste failed. It tells apart a failure before any text can reach the pane from one after.
/// It holds no text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasteError {
    /// The text was refused or the load step failed. Nothing reached the pane.
    NothingSent(AppError),
    /// The paste or Enter step failed or timed out. The text may have reached the pane.
    MaybeSent,
}

impl fmt::Display for PasteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NothingSent(why) => why.fmt(f),
            Self::MaybeSent => f.write_str("the text may have reached the terminal session"),
        }
    }
}

impl std::error::Error for PasteError {}
