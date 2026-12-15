//! The `Tasks` service: its ports, its one lock and the helpers every use case shares.

use crate::delayed::Delayed;
use crate::errors::AppError;
use crate::folder::FolderPlan;
use crate::notify::{NoNotifier, Notifier};
use crate::ports::{Clock, IdSource, LaunchConfig, TaskStore, Tmux};
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, TaskId};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// Refuses a directory that is empty, relative, or holds a NUL, newline or `#`. Existence is left to tmux.
pub(crate) fn check_cwd(cwd: &str) -> Result<(), AppError> {
    if cwd.trim().is_empty() {
        Err(AppError::InvalidInput("the working directory is empty"))
    } else if !cwd.starts_with('/') {
        Err(AppError::InvalidInput("the working directory must be an absolute path"))
    } else if cwd.contains(['\0', '\n']) {
        Err(AppError::InvalidInput("the working directory has a NUL or newline"))
    } else if cwd.contains('#') {
        Err(AppError::InvalidInput("`#` is not supported in the directory path"))
    } else {
        Ok(())
    }
}

/// Refuses a launch argument or path with `#`, because tmux format expansion there is not settled.
pub(crate) fn check_launch(args: &[&str]) -> Result<(), AppError> {
    if args.iter().any(|a| a.contains('\u{1f}')) {
        Err(AppError::InvalidInput("the unit separator is not supported in a launch argument"))
    } else if args.iter().any(|a| a.contains('#')) {
        Err(AppError::InvalidInput("`#` is not supported in a launch argument or Claude path"))
    } else {
        Ok(())
    }
}

/// Task use cases over the ports.
pub struct Tasks {
    pub(crate) store: Box<dyn TaskStore>,
    pub(crate) tmux: Box<dyn Tmux>,
    pub(crate) clock: Box<dyn Clock>,
    pub(crate) ids: Box<dyn IdSource>,
    pub(crate) launch: LaunchConfig,
    /// Set when the config names a tasks root and a good template. Without it no path is planned.
    pub(crate) folders: Option<FolderPlan>,
    /// One lock for every state change: creation, lifecycle actions, deletion and hook events.
    /// `delayed` is a leaf lock: nothing else is taken while it is held.
    pub(crate) changing: Mutex<()>,
    /// The delayed deliveries. Held for a moment only, never across a wait or a call to a port.
    pub(crate) delayed: Mutex<Delayed>,
    /// Told when a topic should change. It never blocks.
    pub(crate) notifier: Arc<dyn Notifier>,
    /// Per task id, the mark of the last displayed message of the turn. Memory only, a leaf lock.
    pub(crate) shown: Mutex<BTreeMap<String, u64>>,
    /// Per task id, the mark of the `Stop` reply sent this turn, so a late display of it is not sent twice.
    pub(crate) replied: Mutex<BTreeMap<String, u64>>,
}

impl Tasks {
    pub fn new(
        store: Box<dyn TaskStore>,
        tmux: Box<dyn Tmux>,
        clock: Box<dyn Clock>,
        ids: Box<dyn IdSource>,
        launch: LaunchConfig,
    ) -> Self {
        Self {
            store,
            tmux,
            clock,
            ids,
            launch,
            folders: None,
            changing: Mutex::new(()),
            delayed: Mutex::default(),
            notifier: Arc::new(NoNotifier),
            shown: Mutex::default(),
            replied: Mutex::default(),
        }
    }

    /// Turns on the planned folder path. The daemon calls it once at start.
    #[must_use]
    pub fn with_folders(self, plan: FolderPlan) -> Self {
        Self { folders: Some(plan), ..self }
    }

    pub(crate) fn guard(&self) -> Result<MutexGuard<'_, ()>, AppError> {
        self.changing.lock().map_err(|_| AppError::Storage)
    }

    /// The wrapper command. `claude` is the flag and the Claude session id: `--session-id` or `--resume`.
    pub(crate) fn wrapper_command(
        &self,
        id: &TaskId,
        runtime_id: &RuntimeId,
        claude: (&str, &ClaudeSessionId),
        extra: &[String],
    ) -> Vec<String> {
        let fixed = [
            self.launch.exe.as_str(),
            "runtime",
            "--task-id",
            id.as_str(),
            "--runtime-id",
            runtime_id.as_str(),
            "--",
            self.launch.claude_path.as_str(),
            claude.0,
            claude.1.as_str(),
            "--settings",
            self.launch.settings_path.as_str(),
        ];
        fixed.iter().map(|s| (*s).to_owned()).chain(extra.iter().cloned()).collect()
    }

    /// The environment of a session. The hook and the wrapper read it.
    pub(crate) fn session_env(&self, id: &TaskId, runtime_id: &RuntimeId) -> Vec<(String, String)> {
        vec![
            ("LOBSTAH_TASK_ID".to_owned(), id.to_string()),
            ("LOBSTAH_RUNTIME_ID".to_owned(), runtime_id.to_string()),
            ("LOBSTAH_SOCKET".to_owned(), self.launch.socket.clone()),
        ]
    }
}
