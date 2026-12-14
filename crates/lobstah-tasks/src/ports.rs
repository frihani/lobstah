//! Task records, input and result types, and the port traits that adapters implement.

use crate::errors::{AppError, PasteError};
use crate::turns::TurnRow;
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, SessionName, ShortId, TaskId};
use lobstah_core::state::{Recovery, Runtime, Turn};
use lobstah_core::task::Lifecycle;

/// A task as the use cases see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRecord {
    pub id: TaskId,
    pub short_id: ShortId,
    pub title: String,
    pub slug: String,
    pub origin: String,
    pub cwd: String,
    pub lifecycle: Lifecycle,
    pub runtime: Runtime,
    pub turn: Turn,
    /// The runtime id that `create_task` handed to the session environment. Rows from before it existed have none.
    pub runtime_id: Option<RuntimeId>,
    pub claude_session_id: ClaudeSessionId,
    pub tmux_session: SessionName,
    /// RFC 3339 UTC.
    pub created_at: String,
    /// RFC 3339 UTC.
    pub updated_at: String,
    /// RFC 3339 UTC. Set when the task becomes done.
    pub completed_at: Option<String>,
    /// What the boot check found. `None` unless it found the session gone.
    pub recovery: Recovery,
    /// True once the wrapper reported that Claude started under `claude_session_id`. Resume then uses `--resume`.
    pub claude_started: bool,
    /// The extra Claude arguments from create. Every resume appends them.
    pub launch_args: Vec<String>,
}

/// The input of `create_task`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewTask {
    pub origin: String,
    pub cwd: String,
    /// Extra arguments for Claude, after the fixed ones.
    pub launch_args: Vec<String>,
    /// An existing Claude session for the task to adopt. The first start resumes it.
    pub adopt_session_id: Option<String>,
}

/// What `create_task` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    pub task_id: TaskId,
    pub runtime_id: RuntimeId,
    pub tmux_session: SessionName,
}

/// What `attach_task` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub task_id: TaskId,
    pub tmux_session: SessionName,
    pub runtime_id: RuntimeId,
    /// True only when this call started a new session.
    pub resumed: bool,
}

/// The runtime fields of a task, written together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeInfo {
    pub runtime_id: Option<RuntimeId>,
    pub runtime: Runtime,
    pub recovery: Recovery,
    pub claude_started: bool,
}

/// A terminal session to start. The command is an argument vector, never a shell string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSpec {
    pub name: SessionName,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub command: Vec<String>,
}

/// Fixed facts the launcher needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchConfig {
    /// Absolute path of this program. The session runs it as the wrapper.
    pub exe: String,
    pub claude_path: String,
    pub settings_path: String,
    pub socket: String,
}

/// The port for task storage. Adapters implement it.
pub trait TaskStore: Send + Sync + crate::idle::StoreParts {
    /// Adds a task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn insert(&self, task: &TaskRecord) -> Result<(), AppError>;

    /// Adds a task whose title and slug come from the directory, in one write. See [`TaskStore::promote`].
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn insert_provisional(&self, task: &TaskRecord) -> Result<(), AppError>;

    /// Returns every task, oldest first.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`] when the store cannot be read.
    fn list(&self) -> Result<Vec<TaskRecord>, AppError>;

    /// Sets the title of the task with exactly this id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    /// Also ends the provisional state, so a first prompt never replaces a title the user chose.
    fn set_title(&self, id: &TaskId, title: &str, updated_at: &str) -> Result<(), AppError>;

    /// Marks a task whose title and slug still come from the directory. Tasks start promoted.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn mark_provisional(&self, id: &TaskId) -> Result<(), AppError>;

    /// Sets title and slug of a provisional task and ends the provisional state.
    /// Returns `false` and changes nothing when the task is not provisional.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn promote(&self, id: &TaskId, title: &str, slug: &str, updated_at: &str) -> Result<bool, AppError>;

    /// Stores the planned folder path of a task. Nothing is created on disk.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when no task has this id, or with [`AppError::Storage`].
    fn set_task_path(&self, id: &TaskId, path: &str) -> Result<(), AppError>;

    /// Every task that has a planned path, as (id, path). A task without one is left out.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn task_paths(&self) -> Result<Vec<(TaskId, String)>, AppError>;

    /// Imported tasks with no planned path, with the path the Go original kept. Empty when nothing was imported.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn adopt_candidates(&self) -> Result<Vec<(TaskId, String)>, AppError> {
        Ok(Vec::new())
    }

    /// Stores the path of a task that has none, and marks the folder as adopted from the Go original.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when the task is gone or already has a path, or with [`AppError::Storage`].
    fn adopt_path(&self, _id: &TaskId, _path: &str) -> Result<(), AppError> {
        Err(AppError::Storage)
    }

    /// True when the folder of the task was adopted from the Go original. Every store must answer: there is no default.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn is_adopted(&self, id: &TaskId) -> Result<bool, AppError>;

    /// True when the task came from the Go import (it has a row in the import history). Every store must answer.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn is_imported(&self, id: &TaskId) -> Result<bool, AppError>;

    /// Sets the lifecycle of the task with exactly this id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn set_lifecycle(&self, id: &TaskId, lifecycle: Lifecycle, updated_at: &str) -> Result<(), AppError>;

    /// Sets the runtime and turn states of the task with exactly this id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn set_states(&self, id: &TaskId, runtime: Runtime, turn: Turn, updated_at: &str) -> Result<(), AppError>;

    /// Sets the lifecycle, runtime and turn of the task with exactly this id in one write.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`]. On failure nothing changes.
    fn set_ended(
        &self,
        id: &TaskId,
        lifecycle: Lifecycle,
        runtime: Runtime,
        turn: Turn,
        updated_at: &str,
    ) -> Result<(), AppError>;

    /// Sets the runtime id, runtime state, recovery state and started flag of the task with exactly this id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn set_runtime(&self, id: &TaskId, info: &RuntimeInfo, updated_at: &str) -> Result<(), AppError>;

    /// Stores one reply of the task and, in the same write, drops all but the newest `keep` of its replies.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`]. On failure nothing changes.
    fn add_reply(&self, id: &TaskId, body: &str, created_at: &str, keep: usize) -> Result<(), AppError>;

    /// The stored replies of the task, newest first.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn replies(&self, id: &TaskId) -> Result<Vec<String>, AppError>;

    /// Drops every stored reply of the task. The task stays.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn delete_replies(&self, id: &TaskId) -> Result<(), AppError>;

    /// Stores the first prompt of the task, once. A second call changes nothing. The text is private.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn set_first_prompt(&self, id: &TaskId, prompt: &str) -> Result<(), AppError>;

    /// The stored first prompt, or empty text when the task has none. Only `keep` reads it.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn first_prompt(&self, id: &TaskId) -> Result<String, AppError>;

    /// Stores the session title to apply when the task is done or archived. Empty text clears it.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn set_pending_title(&self, id: &TaskId, title: &str) -> Result<(), AppError>;

    /// The stored pending title, or `None`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn pending_title(&self, id: &TaskId) -> Result<Option<String>, AppError>;

    /// Sets `starred_at` (`None` clears it) and leaves `updated_at` alone. Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn set_starred(&self, id: &TaskId, starred_at: Option<&str>) -> Result<(), AppError>;

    /// The time the task was starred, or `None`. Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn starred_at(&self, id: &TaskId) -> Result<Option<String>, AppError>;

    /// Opens a turn with the prompt. In one write, a turn still in progress is closed `INTERRUPTED` first.
    /// Fails with [`AppError::Storage`] and changes nothing.
    fn open_turn(&self, id: &TaskId, prompt: &str, now: &str) -> Result<(), AppError>;

    /// Closes the turn in progress: `COMPLETED` with the reply, `INTERRUPTED` when `reply` is `None`.
    /// True when a turn was closed. Fails with [`AppError::Storage`].
    fn close_turn(&self, id: &TaskId, reply: Option<&str>, now: &str) -> Result<bool, AppError>;

    /// How many turns of the task are not in progress. Fails with [`AppError::Storage`].
    fn count_finished_turns(&self, id: &TaskId) -> Result<usize, AppError>;

    /// Every turn of the task, oldest first. Fails with [`AppError::Storage`].
    fn turns(&self, id: &TaskId) -> Result<Vec<TurnRow>, AppError>;

    /// Removes the task with exactly this id and every row it owns, in one transaction. Another task is never touched.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn delete(&self, id: &TaskId) -> Result<(), AppError>;
}

/// One session as `list_sessions` reads it. The tags are empty for a session made before tags existed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSession {
    pub name: String,
    pub runtime_id: Option<String>,
    pub task_id: Option<String>,
}

/// The port for terminal sessions.
pub trait Tmux: Send + Sync {
    /// Starts a detached session.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`].
    fn create_session(&self, spec: &SessionSpec) -> Result<(), AppError>;

    /// Tells whether a session with exactly this name exists.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when tmux cannot run.
    fn has_session(&self, name: &SessionName) -> Result<bool, AppError>;

    /// Kills the session with exactly this name.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`].
    fn kill_session(&self, name: &SessionName) -> Result<(), AppError>;

    /// Lists every session on the daemon's own server. No server means an empty list.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when tmux cannot run, runs past the time limit or fails for another reason.
    fn list_sessions(&self) -> Result<Vec<LiveSession>, AppError>;

    /// Types one line of text into the pane of the session with exactly this name and presses Enter.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for text with a control character or a newline,
    /// and with [`AppError::Runtime`] when the session cannot be written.
    fn send_line(&self, name: &SessionName, text: &str) -> Result<(), AppError>;

    /// Pastes `text` and Enter into the pane of the session. The text keeps its newlines and Unicode.
    /// The caller has checked the text with `lobstah_core::input::text_ok`.
    ///
    /// # Errors
    ///
    /// Fails with [`PasteError::NothingSent`] when no text can have reached the pane,
    /// and with [`PasteError::MaybeSent`] when the paste or Enter step fails or runs past its time limit.
    fn paste_text(&self, name: &SessionName, text: &str) -> Result<(), PasteError>;

    /// Presses one named key in the pane of the session with exactly this name. No user text reaches tmux.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when the session cannot be written.
    fn send_key(&self, name: &SessionName, key: Key) -> Result<(), AppError>;

    /// Reads the visible text and `lines` of scrollback of the session's pane, with no escape codes. `None` when
    /// the session has no pane to read. The default reads nothing.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`] when tmux cannot run or runs past the time limit.
    fn capture_pane(&self, _name: &SessionName, _lines: u32) -> Result<Option<String>, AppError> {
        Ok(None)
    }
}

/// A key the daemon may press. The set is closed: tmux gets a fixed name, never text from a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// Control and C, the interrupt of section 31.3.
    CtrlC,
}

/// The port for the current time.
pub trait Clock: Send + Sync {
    /// Now, as RFC 3339 UTC.
    fn now(&self) -> String;
}

/// The port for new random ids.
pub trait IdSource: Send + Sync {
    /// 16 random bytes for a new UUID v4.
    fn uuid_bytes(&self) -> [u8; 16];
}

/// What a lifecycle action did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The task after the action.
    pub task: TaskRecord,
    /// False when the task was already in the target state.
    pub changed: bool,
}

/// Whether a caller accepts stopping a task whose turn is `WORKING`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Force {
    No,
    Yes,
}

pub use crate::hook_event::HookEvent;
