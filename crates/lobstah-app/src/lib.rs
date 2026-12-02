//! Use cases and the port traits that adapters implement.

use std::fmt;
use std::sync::{Mutex, MutexGuard};

use lobstah_domain::ids::{ClaudeSessionId, RuntimeId, SessionName, ShortId, TaskId};
use lobstah_domain::naming::{self, Candidate, Selection};
use lobstah_domain::state::{
    AttachFacts, AttachPlan, ClaudeArg, ExitEffect, ExitStatus, HookKind, Recovery, Refusal, Runtime, States, Turn,
    apply_hook, classify_lost, end_turn, needs_force, on_exit, plan_attach, stop_states,
};
use lobstah_domain::task::{Action, Lifecycle, transition};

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
}

/// The input of `create_task`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewTask {
    pub origin: String,
    pub cwd: String,
    /// Extra arguments for Claude, after the fixed ones.
    pub launch_args: Vec<String>,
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

/// The port for task storage. Adapters implement it.
pub trait TaskStore: Send + Sync {
    /// Adds a task.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Storage`].
    fn insert(&self, task: &TaskRecord) -> Result<(), AppError>;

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
    fn set_title(&self, id: &TaskId, title: &str, updated_at: &str) -> Result<(), AppError>;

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

    /// Removes the task with exactly this id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn delete(&self, id: &TaskId) -> Result<(), AppError>;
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

/// The parts of a Claude hook event that the use case reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookEvent {
    /// The `hook_event_name` field.
    pub name: String,
    /// The `session_id` field, `None` when it is absent or not a UUID.
    pub session_id: Option<ClaudeSessionId>,
}

/// What `delete_task` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deleted {
    /// Nothing was removed. The caller must confirm.
    Preview(TaskRecord),
    /// The task and its session are gone.
    Removed(TaskRecord),
}

/// Refuses a directory that is empty, relative, or holds a NUL, newline or `#`. Existence is left to tmux.
fn check_cwd(cwd: &str) -> Result<(), AppError> {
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
fn check_launch(args: &[&str]) -> Result<(), AppError> {
    if args.iter().any(|a| a.contains('#')) {
        Err(AppError::InvalidInput("`#` is not supported in a launch argument or Claude path"))
    } else {
        Ok(())
    }
}

/// Task use cases over the ports.
pub struct Tasks {
    store: Box<dyn TaskStore>,
    tmux: Box<dyn Tmux>,
    clock: Box<dyn Clock>,
    ids: Box<dyn IdSource>,
    launch: LaunchConfig,
    /// One lock for every state change: creation, lifecycle actions, deletion and hook events.
    /// It is the only lock in this type, so there is no lock order to break.
    changing: Mutex<()>,
}

impl Tasks {
    pub fn new(
        store: Box<dyn TaskStore>,
        tmux: Box<dyn Tmux>,
        clock: Box<dyn Clock>,
        ids: Box<dyn IdSource>,
        launch: LaunchConfig,
    ) -> Self {
        Self { store, tmux, clock, ids, launch, changing: Mutex::new(()) }
    }

    fn guard(&self) -> Result<MutexGuard<'_, ()>, AppError> {
        self.changing.lock().map_err(|_| AppError::Storage)
    }

    /// The wrapper command. `claude` is the flag and the Claude session id: `--session-id` or `--resume`.
    fn wrapper_command(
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
    fn session_env(&self, id: &TaskId, runtime_id: &RuntimeId) -> Vec<(String, String)> {
        vec![
            ("LOBSTAH_TASK_ID".to_owned(), id.to_string()),
            ("LOBSTAH_RUNTIME_ID".to_owned(), runtime_id.to_string()),
            ("LOBSTAH_SOCKET".to_owned(), self.launch.socket.clone()),
        ]
    }

    /// Creates a task and starts its terminal session. The title is the last part of the directory.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for a directory that is empty, not absolute, or has a
    /// NUL, newline or `#`, or a launch argument with `#`, [`AppError::Runtime`] when the session does not start, and [`AppError::Storage`] when the task is not saved. A session
    /// that was started is then killed by its exact name.
    pub fn create_task(&self, input: &NewTask) -> Result<Created, AppError> {
        let cwd = input.cwd.as_str();
        check_cwd(cwd)?;
        let launch_args: Vec<&str> = input.launch_args.iter().map(String::as_str).collect();
        check_launch(&launch_args)?;
        check_launch(&[&self.launch.exe, &self.launch.claude_path, &self.launch.settings_path])?;
        let _changing = self.guard()?;
        let existing = self.store.list()?;
        let id = (0..8)
            .map(|_| TaskId::from_bytes(self.ids.uuid_bytes()))
            .find(|id| {
                let short = naming::short_id(id);
                !existing.iter().any(|t| t.short_id == short)
            })
            .ok_or(AppError::Storage)?;
        let runtime_id = RuntimeId::from_bytes(self.ids.uuid_bytes());
        let claude_session_id = ClaudeSessionId::from_bytes(self.ids.uuid_bytes());
        let short_id = naming::short_id(&id);
        let part = cwd.rsplit('/').find(|part| !part.is_empty()).unwrap_or("");
        let cleaned = naming::clean_title(part);
        let title = if cleaned.is_empty() { naming::untitled(short_id.as_str()) } else { cleaned };
        let taken: Vec<&str> = existing.iter().map(|t| t.slug.as_str()).collect();
        let slug = naming::unique_slug(&naming::slug(&title, short_id.as_str()), short_id.as_str(), &taken);
        let tmux_session = naming::session_name(&short_id, &slug)
            .map_err(|_| AppError::InvalidInput("the session name has a character tmux treats as special"))?;
        let command = self.wrapper_command(&id, &runtime_id, ("--session-id", &claude_session_id), &input.launch_args);
        let env = self.session_env(&id, &runtime_id);
        let spec = SessionSpec { name: tmux_session.clone(), cwd: cwd.to_owned(), env, command };
        if self.tmux.has_session(&tmux_session)? {
            return Err(AppError::Runtime);
        }
        if let Err(e) = self.tmux.create_session(&spec) {
            // The name is one this call made, so this kills only a half-made session.
            let _ = self.tmux.kill_session(&tmux_session);
            return Err(e);
        }
        let now = self.clock.now();
        let origin = if input.origin.trim().is_empty() { "desktop" } else { input.origin.trim() };
        let record = TaskRecord {
            id: id.clone(),
            short_id,
            title,
            slug,
            origin: origin.to_owned(),
            cwd: cwd.to_owned(),
            lifecycle: Lifecycle::Open,
            runtime: Runtime::Starting,
            turn: Turn::New,
            runtime_id: Some(runtime_id.clone()),
            claude_session_id,
            tmux_session: tmux_session.clone(),
            created_at: now.clone(),
            updated_at: now,
            completed_at: None,
            recovery: Recovery::None,
            claude_started: false,
        };
        if let Err(e) = self.store.insert(&record) {
            let _ = self.tmux.kill_session(&tmux_session);
            return Err(e);
        }
        Ok(Created { task_id: id, runtime_id, tmux_session })
    }

    /// Lists open tasks, or every task when `all` is set.
    ///
    /// # Errors
    ///
    /// Fails when the store fails.
    pub fn list_tasks(&self, all: bool) -> Result<Vec<TaskRecord>, AppError> {
        let tasks = self.store.list()?;
        Ok(tasks.into_iter().filter(|t| all || t.lifecycle == Lifecycle::Open).collect())
    }

    /// Finds the one task that `selector` matches, in any lifecycle state.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for an empty selector, [`AppError::NotFound`],
    /// [`AppError::Ambiguous`] or the store's error.
    pub fn get_task(&self, selector: &str) -> Result<TaskRecord, AppError> {
        let selector = selector.trim();
        if selector.is_empty() {
            return Err(AppError::InvalidInput("the task selector is empty"));
        }
        let all = self.store.list()?;
        let candidates: Vec<Candidate<'_>> =
            all.iter().map(|t| Candidate { id: t.id.as_str(), slug: &t.slug, title: &t.title }).collect();
        match naming::select(selector, &candidates) {
            Selection::One(i) => all.get(i).cloned().ok_or(AppError::NotFound),
            Selection::Many => Err(AppError::Ambiguous),
            Selection::NoMatch => Err(AppError::NotFound),
        }
    }

    /// Renames the task that `selector` matches.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for an empty selector or title,
    /// and with the lookup or store error otherwise.
    pub fn rename_task(&self, selector: &str, title: &str) -> Result<TaskRecord, AppError> {
        let title = naming::clean_title(title);
        if title.is_empty() {
            return Err(AppError::InvalidInput("the title is empty"));
        }
        let task = self.get_task(selector)?;
        let now = self.clock.now();
        self.store.set_title(&task.id, &title, &now)?;
        Ok(TaskRecord { title, updated_at: now, ..task })
    }

    /// Marks the task done and stops its session. The runtime becomes `NONE`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidTransition`] for an archived task, [`AppError::Working`] when the
    /// turn is `WORKING` and `force` is `No`, or with the lookup or store error.
    pub fn complete_task(&self, selector: &str, force: Force) -> Result<Moved, AppError> {
        self.apply(selector, Action::MarkDone, force)
    }

    /// Archives the task and stops its session. The runtime becomes `NONE`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Working`] when the turn is `WORKING` and `force` is `No`, or with the lookup or store error.
    pub fn archive_task(&self, selector: &str, force: Force) -> Result<Moved, AppError> {
        self.apply(selector, Action::Archive, force)
    }

    /// Moves a done or archived task back to open. The session is not started again.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error.
    pub fn reopen_task(&self, selector: &str) -> Result<Moved, AppError> {
        self.apply(selector, Action::Reopen, Force::No)
    }

    fn apply(&self, selector: &str, action: Action, force: Force) -> Result<Moved, AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        let outcome = transition(task.lifecycle, action).map_err(|_| AppError::InvalidTransition)?;
        let to = outcome.state();
        if to == task.lifecycle {
            return Ok(Moved { task, changed: false });
        }
        let finishing = action != Action::Reopen;
        if finishing && force == Force::No && needs_force(States { runtime: task.runtime, turn: task.turn }) {
            return Err(AppError::Working);
        }
        let now = self.clock.now();
        if !finishing {
            self.store.set_lifecycle(&task.id, to, &now)?;
            return Ok(Moved { task: TaskRecord { lifecycle: to, updated_at: now, ..task }, changed: true });
        }
        // One write: a finished task has no runtime and no turn in flight. Save first, then stop the session.
        let turn = end_turn(task.turn);
        self.store.set_ended(&task.id, to, Runtime::None, turn, &now)?;
        // Best effort: the state is saved, and the session may already be gone.
        let _ = self.tmux.kill_session(&task.tmux_session);
        Ok(Moved {
            task: TaskRecord { lifecycle: to, runtime: Runtime::None, turn, updated_at: now, ..task },
            changed: true,
        })
    }

    /// Without `confirm`, returns the task and changes nothing. With it, kills the task's
    /// session by its exact stored name, then removes the task.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error, with [`AppError::Working`] when the turn is `WORKING`
    /// and `force` is `No`, and with [`AppError::Runtime`] when the
    /// session cannot be killed and still exists. The task is then kept.
    pub fn delete_task(&self, selector: &str, confirm: bool, force: Force) -> Result<Deleted, AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        if !confirm {
            return Ok(Deleted::Preview(task));
        }
        if force == Force::No && needs_force(States { runtime: task.runtime, turn: task.turn }) {
            return Err(AppError::Working);
        }
        if let Err(e) = self.tmux.kill_session(&task.tmux_session)
            && self.tmux.has_session(&task.tmux_session)?
        {
            return Err(e);
        }
        self.store.delete(&task.id)?;
        Ok(Deleted::Removed(task))
    }

    /// Tells whether the task's session exists: an open task with a `Starting` or `Live` runtime and a tmux session.
    ///
    /// This costs one tmux call per such task, which is fine for a local list. A tmux failure counts as not alive, which only shows in the list and changes no state.
    pub fn session_alive(&self, task: &TaskRecord) -> bool {
        task.lifecycle == Lifecycle::Open
            && matches!(task.runtime, Runtime::Starting | Runtime::Live)
            && self.tmux.has_session(&task.tmux_session).unwrap_or(false)
    }

    /// Records that Claude started under the task's session id. A later resume then uses `--resume`.
    ///
    /// A report from a runtime id that is not the task's current one is refused, so a replaced session cannot set it.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when no task has this id and runtime id, or with the store error.
    pub fn runtime_started(&self, task_id: &TaskId, runtime_id: &RuntimeId) -> Result<(), AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let task = all
            .iter()
            .find(|t| t.id == *task_id && t.runtime_id.as_ref() == Some(runtime_id))
            .ok_or(AppError::NotFound)?;
        if task.claude_started {
            return Ok(());
        }
        let info = RuntimeInfo {
            runtime_id: task.runtime_id.clone(),
            runtime: task.runtime,
            recovery: task.recovery,
            claude_started: true,
        };
        self.store.set_runtime(&task.id, &info, &self.clock.now())
    }

    /// Hands back the task's live session, or starts a new one that resumes Claude. `plan_attach` decides.
    ///
    /// With `reopen`, a done or archived task is planned as open, and the reopen is saved only after the
    /// attach succeeds. A refusal or a tmux failure leaves the lifecycle as it was. A session is killed
    /// only when its runtime is not `STARTING` or `LIVE`. A tmux failure kills nothing and fails the call.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error, [`AppError::TaskDone`], [`AppError::RecoveryRequired`], or
    /// [`AppError::Runtime`] when tmux cannot be used.
    pub fn attach_task(&self, selector: &str, reopen: bool) -> Result<Attached, AppError> {
        let _changing = self.guard()?;
        let found = self.get_task(selector)?;
        let reopening = reopen && found.lifecycle != Lifecycle::Open;
        let task = if reopening {
            TaskRecord { lifecycle: Lifecycle::Open, completed_at: None, updated_at: self.clock.now(), ..found }
        } else {
            found
        };
        let facts = |session_exists: bool| AttachFacts {
            lifecycle: task.lifecycle,
            recovery: task.recovery,
            runtime: task.runtime,
            session_exists,
            claude_started: task.claude_started,
        };
        // A refusal does not depend on tmux, so tmux is asked only when the plan needs the answer.
        let plan = match plan_attach(facts(false)) {
            refused @ AttachPlan::Refuse(_) => refused,
            _ => plan_attach(facts(self.tmux.has_session(&task.tmux_session)?)),
        };
        let attached = match plan {
            AttachPlan::Refuse(Refusal::Done) => Err(AppError::TaskDone),
            AttachPlan::Refuse(Refusal::RecoveryRequired) => Err(AppError::RecoveryRequired),
            AttachPlan::Return => {
                let runtime_id = task.runtime_id.clone().ok_or(AppError::Runtime)?;
                Ok(Attached {
                    task_id: task.id.clone(),
                    tmux_session: task.tmux_session.clone(),
                    runtime_id,
                    resumed: false,
                })
            }
            AttachPlan::Resume { claude, stale_session } => self.resume(&task, claude, stale_session),
        }?;
        if reopening {
            self.store.set_lifecycle(&task.id, Lifecycle::Open, &task.updated_at)?;
        }
        Ok(attached)
    }

    /// Starts a new runtime for the task in a session of the same name. The caller holds the lock.
    fn resume(&self, task: &TaskRecord, claude: ClaudeArg, stale_session: bool) -> Result<Attached, AppError> {
        check_cwd(&task.cwd)?;
        check_launch(&[&self.launch.exe, &self.launch.claude_path, &self.launch.settings_path])?;
        let runtime_id = RuntimeId::from_bytes(self.ids.uuid_bytes());
        let flag = match claude {
            ClaudeArg::Resume => "--resume",
            ClaudeArg::SessionId => "--session-id",
        };
        let spec = SessionSpec {
            name: task.tmux_session.clone(),
            cwd: task.cwd.clone(),
            env: self.session_env(&task.id, &runtime_id),
            command: self.wrapper_command(&task.id, &runtime_id, (flag, &task.claude_session_id), &[]),
        };
        if stale_session {
            // `plan_attach` sets this only when the exact session exists and the runtime is not STARTING or LIVE.
            // A boot check that saw the session gone now finds it again only if the daemon made it, so no extra guard.
            self.tmux.kill_session(&task.tmux_session)?;
        }
        self.tmux.create_session(&spec)?;
        let info = RuntimeInfo {
            runtime_id: Some(runtime_id.clone()),
            runtime: Runtime::Starting,
            recovery: Recovery::None,
            claude_started: task.claude_started,
        };
        if let Err(e) = self.store.set_runtime(&task.id, &info, &self.clock.now()) {
            // The name is the one this call just created, so this kills only that session.
            let _ = self.tmux.kill_session(&task.tmux_session);
            return Err(e);
        }
        Ok(Attached { task_id: task.id.clone(), tmux_session: task.tmux_session.clone(), runtime_id, resumed: true })
    }

    /// Checks each task recorded `STARTING` or `LIVE` once, at daemon start. It never starts or kills a session.
    ///
    /// A session that still exists changes nothing. A missing one is classified by `classify_lost`.
    /// When tmux cannot be run, nothing changes.
    pub fn reconcile_boot(&self) {
        let Ok(_changing) = self.guard() else { return };
        let Ok(all) = self.store.list() else { return };
        for task in all.iter().filter(|t| matches!(t.runtime, Runtime::Starting | Runtime::Live)) {
            match self.tmux.has_session(&task.tmux_session) {
                Ok(true) => {}
                Ok(false) => {
                    let (runtime, recovery) = classify_lost(task.turn);
                    let info = RuntimeInfo {
                        runtime_id: task.runtime_id.clone(),
                        runtime,
                        recovery,
                        claude_started: task.claude_started,
                    };
                    let _ = self.store.set_runtime(&task.id, &info, &self.clock.now());
                }
                Err(_) => return,
            }
        }
    }

    /// Applies the wrapper's report that Claude ended.
    ///
    /// It acts only when the runtime id is the task's current one and the runtime was still expected to be
    /// alive. A report that follows a stop, done, archive or exit therefore changes nothing. A clean exit
    /// marks an open task done. Any other exit leaves it open. Both set the runtime to `NONE`.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when no task has this id and runtime id, or with the store error.
    pub fn runtime_exited(&self, task_id: &TaskId, runtime_id: &RuntimeId, status: ExitStatus) -> Result<(), AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let task = all
            .iter()
            .find(|t| t.id == *task_id && t.runtime_id.as_ref() == Some(runtime_id))
            .ok_or(AppError::NotFound)?;
        match on_exit(States { runtime: task.runtime, turn: task.turn }, status) {
            ExitEffect::Nothing => Ok(()),
            ExitEffect::Ended { done: true, turn } if task.lifecycle == Lifecycle::Open => {
                self.store.set_ended(&task.id, Lifecycle::Done, Runtime::None, turn, &self.clock.now())
            }
            ExitEffect::Ended { turn, .. } => self.store.set_states(&task.id, Runtime::None, turn, &self.clock.now()),
        }
    }

    /// Stops the session and keeps the task open. The runtime becomes `PAUSED` and a working turn ends.
    ///
    /// The state is saved in one write, then the session is killed by its exact stored name. A repeat on a
    /// task with no session succeeds. No `force` is needed: the task stays open and can resume.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error.
    pub fn stop_task(&self, selector: &str) -> Result<TaskRecord, AppError> {
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        let next = stop_states(States { runtime: task.runtime, turn: task.turn });
        let now = self.clock.now();
        self.store.set_states(&task.id, next.runtime, next.turn, &now)?;
        // Best effort: the state is saved, and the session may already be gone.
        let _ = self.tmux.kill_session(&task.tmux_session);
        Ok(TaskRecord { runtime: next.runtime, turn: next.turn, updated_at: now, ..task })
    }

    /// Applies one Claude hook event to the task it belongs to.
    ///
    /// The task is found by id, then by runtime id, then by the Claude session id of the event.
    /// An event that changes nothing is a success.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] when no task matches, or with the store error.
    pub fn hook_event(
        &self,
        task_id: Option<&TaskId>,
        runtime_id: Option<&RuntimeId>,
        event: &HookEvent,
    ) -> Result<(), AppError> {
        let _changing = self.guard()?;
        let all = self.store.list()?;
        let session = event.session_id.as_ref();
        let task = [
            all.iter().find(|t| task_id.is_some_and(|id| t.id == *id)),
            all.iter().find(|t| runtime_id.is_some_and(|id| t.runtime_id.as_ref() == Some(id))),
            all.iter().find(|t| session.is_some_and(|s| t.claude_session_id == *s)),
        ]
        .into_iter()
        .flatten()
        .next()
        .ok_or(AppError::NotFound)?;
        let matches = session.is_some_and(|s| task.claude_session_id == *s);
        let now_states = States { runtime: task.runtime, turn: task.turn };
        match apply_hook(HookKind::from_name(&event.name), now_states, matches) {
            Some(next) => self.store.set_states(&task.id, next.runtime, next.turn, &self.clock.now()),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Mem {
        rows: Arc<Mutex<Vec<TaskRecord>>>,
        fail_insert: bool,
        /// Sleep before `set_states` writes, to open a window between a read and a write.
        states_delay: std::time::Duration,
    }

    impl TaskStore for Mem {
        fn insert(&self, task: &TaskRecord) -> Result<(), AppError> {
            if self.fail_insert {
                return Err(AppError::Storage);
            }
            self.rows.lock().map_err(|_| AppError::Storage)?.push(task.clone());
            Ok(())
        }

        fn list(&self) -> Result<Vec<TaskRecord>, AppError> {
            Ok(self.rows.lock().map_err(|_| AppError::Storage)?.clone())
        }

        fn set_title(&self, id: &TaskId, title: &str, at: &str) -> Result<(), AppError> {
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
            let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
            title.clone_into(&mut row.title);
            at.clone_into(&mut row.updated_at);
            Ok(())
        }

        fn set_lifecycle(&self, id: &TaskId, lifecycle: Lifecycle, at: &str) -> Result<(), AppError> {
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
            let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
            row.lifecycle = lifecycle;
            at.clone_into(&mut row.updated_at);
            Ok(())
        }

        fn set_states(&self, id: &TaskId, runtime: Runtime, turn: Turn, at: &str) -> Result<(), AppError> {
            std::thread::sleep(self.states_delay);
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
            let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
            (row.runtime, row.turn) = (runtime, turn);
            at.clone_into(&mut row.updated_at);
            Ok(())
        }

        fn set_ended(&self, id: &TaskId, lc: Lifecycle, rt: Runtime, turn: Turn, at: &str) -> Result<(), AppError> {
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
            let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
            (row.lifecycle, row.runtime, row.turn) = (lc, rt, turn);
            at.clone_into(&mut row.updated_at);
            Ok(())
        }

        fn set_runtime(&self, id: &TaskId, info: &RuntimeInfo, at: &str) -> Result<(), AppError> {
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
            let row = rows.iter_mut().find(|t| t.id == *id).ok_or(AppError::NotFound)?;
            row.runtime_id.clone_from(&info.runtime_id);
            (row.runtime, row.recovery, row.claude_started) = (info.runtime, info.recovery, info.claude_started);
            at.clone_into(&mut row.updated_at);
            Ok(())
        }

        fn delete(&self, id: &TaskId) -> Result<(), AppError> {
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: retain edits in place
            let before = rows.len();
            rows.retain(|t| t.id != *id);
            if rows.len() == before { Err(AppError::NotFound) } else { Ok(()) }
        }
    }

    #[derive(Clone, Default)]
    struct FakeTmux {
        created: Arc<Mutex<Vec<SessionSpec>>>,
        killed: Arc<Mutex<Vec<String>>>,
        calls: Arc<Mutex<Vec<String>>>,
        existing: Vec<String>,
        fail: bool,
        kill_fails: bool,
        delay: std::time::Duration,
        kill_delay: std::time::Duration,
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
        /// Every call fails the name check, as the real adapter does for a bad name. Nothing is logged.
        reject_names: bool,
    }

    impl FakeTmux {
        fn log(&self, call: String) {
            if let Ok(calls) = self.calls.lock().as_deref_mut() {
                calls.push(call);
            }
        }
    }

    impl Tmux for FakeTmux {
        fn create_session(&self, spec: &SessionSpec) -> Result<(), AppError> {
            if self.reject_names {
                return Err(AppError::InvalidInput("bad name"));
            }
            self.log(format!("create:{}", spec.name));
            std::thread::sleep(self.delay);
            if self.fail {
                return Err(AppError::Runtime);
            }
            self.created.lock().map_err(|_| AppError::Runtime)?.push(spec.clone());
            Ok(())
        }

        fn has_session(&self, name: &SessionName) -> Result<bool, AppError> {
            if self.reject_names {
                return Err(AppError::InvalidInput("bad name"));
            }
            self.log(format!("has:{name}"));
            Ok(self.existing.iter().any(|n| n == name.as_str()))
        }

        fn kill_session(&self, name: &SessionName) -> Result<(), AppError> {
            if self.reject_names {
                return Err(AppError::InvalidInput("bad name"));
            }
            self.log(format!("kill:{name}"));
            let inside = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(inside, Ordering::SeqCst);
            std::thread::sleep(self.kill_delay);
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.killed.lock().map_err(|_| AppError::Runtime)?.push(name.to_string());
            if self.kill_fails { Err(AppError::Runtime) } else { Ok(()) }
        }
    }

    struct Fixed;

    impl Clock for Fixed {
        fn now(&self) -> String {
            "2030-01-02T03:04:05Z".to_owned()
        }
    }

    #[derive(Default)]
    struct Seq(AtomicUsize);

    impl IdSource for Seq {
        fn uuid_bytes(&self) -> [u8; 16] {
            let n = u32::try_from(self.0.fetch_add(1, Ordering::SeqCst) + 1).unwrap_or(0).to_be_bytes();
            [n[1], n[2], n[3], 0, 0, 0, 0x40, 0, 0x80, 0, 0, 0, 0, 0, 0, 0]
        }
    }

    fn launch() -> LaunchConfig {
        LaunchConfig {
            exe: "/bin/lobstah".to_owned(),
            claude_path: "/bin/claude".to_owned(),
            settings_path: "/cfg/claude-settings.json".to_owned(),
            socket: "/run/l.sock".to_owned(),
        }
    }

    fn make(mem: &Mem, tmux: &FakeTmux) -> Tasks {
        Tasks::new(Box::new(mem.clone()), Box::new(tmux.clone()), Box::new(Fixed), Box::new(Seq::default()), launch())
    }

    fn input(cwd: &str) -> NewTask {
        NewTask { origin: "desktop".to_owned(), cwd: cwd.to_owned(), launch_args: vec!["--x".to_owned()] }
    }

    #[test]
    fn create_starts_a_session_with_the_launch_argv_and_saves_the_task() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let made = make(&mem, &tmux).create_task(&input("/w/My Proj/")).unwrap();
        assert_eq!(made.task_id.as_str(), "00000100-0000-4000-8000-000000000000");
        assert_eq!(made.runtime_id.as_str(), "00000200-0000-4000-8000-000000000000");
        assert_eq!(made.tmux_session.as_str(), "lb-000001-my-proj");
        let spec = tmux.created.lock().unwrap()[0].clone();
        assert_eq!(spec.name, made.tmux_session);
        assert_eq!(spec.cwd, "/w/My Proj/");
        assert_eq!(
            spec.command,
            [
                "/bin/lobstah",
                "runtime",
                "--task-id",
                "00000100-0000-4000-8000-000000000000",
                "--runtime-id",
                "00000200-0000-4000-8000-000000000000",
                "--",
                "/bin/claude",
                "--session-id",
                "00000300-0000-4000-8000-000000000000",
                "--settings",
                "/cfg/claude-settings.json",
                "--x"
            ]
        );
        assert!(spec.env.contains(&("LOBSTAH_TASK_ID".to_owned(), made.task_id.to_string())));
        assert!(spec.env.contains(&("LOBSTAH_RUNTIME_ID".to_owned(), made.runtime_id.to_string())));
        assert!(spec.env.contains(&("LOBSTAH_SOCKET".to_owned(), "/run/l.sock".to_owned())));
        let row = mem.rows.lock().unwrap()[0].clone();
        assert_eq!(
            (row.title.as_str(), row.lifecycle, row.created_at.as_str()),
            ("My Proj", Lifecycle::Open, "2030-01-02T03:04:05Z")
        );
    }

    #[test]
    fn create_rejects_an_empty_directory_and_starts_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        assert!(matches!(make(&mem, &tmux).create_task(&input("  ")), Err(AppError::InvalidInput(_))));
        assert!(tmux.created.lock().unwrap().is_empty());
    }

    #[test]
    fn a_path_is_validated_as_given_without_trimming() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        assert!(matches!(app.create_task(&input("  ")), Err(AppError::InvalidInput(_))));
        assert!(matches!(app.create_task(&input(" /w/p")), Err(AppError::InvalidInput(_))));
        app.create_task(&input("/w/ p ")).unwrap();
        assert_eq!(tmux.created.lock().unwrap()[0].cwd, "/w/ p ");
        assert_eq!(mem.rows.lock().unwrap()[0].cwd, "/w/ p ");
    }

    #[test]
    fn a_hash_in_the_directory_or_a_launch_argument_is_refused() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        let err = app.create_task(&input("/w/a#b")).unwrap_err();
        assert_eq!(err, AppError::InvalidInput("`#` is not supported in the directory path"));
        let args = NewTask { launch_args: vec!["--name=a#b".to_owned()], ..input("/w/p") };
        assert!(matches!(app.create_task(&args), Err(AppError::InvalidInput(_))));
        let bad_path = LaunchConfig { claude_path: "/b#/claude".to_owned(), ..launch() };
        let other = Tasks::new(
            Box::new(mem.clone()),
            Box::new(tmux.clone()),
            Box::new(Fixed),
            Box::new(Seq::default()),
            bad_path,
        );
        assert!(matches!(other.create_task(&input("/w/p")), Err(AppError::InvalidInput(_))));
        let bad_settings = LaunchConfig { settings_path: "/c#/s.json".to_owned(), ..launch() };
        let third =
            Tasks::new(Box::new(mem), Box::new(tmux.clone()), Box::new(Fixed), Box::new(Seq::default()), bad_settings);
        assert!(matches!(third.create_task(&input("/w/p")), Err(AppError::InvalidInput(_))));
        assert!(tmux.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_long_directory_name_is_collapsed_and_capped_like_a_rename() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        app.create_task(&input(&format!("/w/{}", "ab  cd".repeat(30)))).unwrap();
        let title = mem.rows.lock().unwrap()[0].title.clone();
        assert_eq!(title.chars().count(), naming::TITLE_MAX);
        assert!(!title.contains("  "));
        let renamed = app.rename_task("000001", &format!(" a   b {}", "z".repeat(100))).unwrap();
        assert_eq!(renamed.title.chars().count(), naming::TITLE_MAX);
        assert!(renamed.title.starts_with("a b z"));
    }

    #[test]
    fn two_threads_creating_from_one_directory_get_different_slugs_and_sessions() {
        let (mem, tmux) =
            (Mem::default(), FakeTmux { delay: std::time::Duration::from_millis(100), ..FakeTmux::default() });
        let app = make(&mem, &tmux);
        let made: Vec<Created> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..2).map(|_| s.spawn(|| app.create_task(&input("/w/p")))).collect();
            handles.into_iter().filter_map(|h| h.join().ok()?.ok()).collect()
        });
        assert_eq!(made.len(), 2);
        let rows = mem.rows.lock().unwrap().clone();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].slug, rows[1].slug);
        assert_ne!(made[0].tmux_session, made[1].tmux_session);
    }

    #[test]
    fn a_failed_session_saves_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux { fail: true, ..FakeTmux::default() });
        assert_eq!(make(&mem, &tmux).create_task(&input("/w/p")), Err(AppError::Runtime));
        assert!(mem.rows.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failed_new_session_runs_one_kill_of_that_exact_name_after_it() {
        let (mem, tmux) = (Mem::default(), FakeTmux { fail: true, ..FakeTmux::default() });
        let _ = make(&mem, &tmux).create_task(&input("/w/p"));
        assert_eq!(*tmux.calls.lock().unwrap(), ["has:lb-000001-p", "create:lb-000001-p", "kill:lb-000001-p"]);
    }

    #[test]
    fn a_name_already_in_tmux_is_refused_and_never_killed() {
        let (mem, tmux) =
            (Mem::default(), FakeTmux { existing: vec!["lb-000001-p".to_owned()], ..FakeTmux::default() });
        assert_eq!(make(&mem, &tmux).create_task(&input("/w/p")), Err(AppError::Runtime));
        assert_eq!(*tmux.calls.lock().unwrap(), ["has:lb-000001-p"]);
    }

    #[test]
    fn a_bad_directory_is_refused_before_any_tmux_call() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        for cwd in ["rel/dir", "./x", "/w/a\nb", "/w/a\0b"] {
            assert!(matches!(app.create_task(&input(cwd)), Err(AppError::InvalidInput(_))), "{cwd:?}");
        }
        assert!(tmux.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn the_same_directory_twice_gives_different_slugs_and_exact_select_works() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        let first = app.create_task(&input("/w/p")).unwrap();
        let second = app.create_task(&input("/w/p")).unwrap();
        let rows = mem.rows.lock().unwrap().clone();
        assert_eq!((rows[0].slug.as_str(), rows[1].slug.as_str()), ("p", "p-000004"));
        assert_ne!(first.tmux_session, second.tmux_session);
        assert_eq!(second.tmux_session.as_str(), "lb-000004-p-000004");
        assert_eq!(app.get_task("p").unwrap().id, first.task_id);
        assert_eq!(app.get_task("p-000004").unwrap().id, second.task_id);
    }

    #[test]
    fn the_root_directory_gets_the_untitled_title() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        make(&mem, &tmux).create_task(&input("/")).unwrap();
        let row = mem.rows.lock().unwrap()[0].clone();
        assert_eq!((row.title.as_str(), row.slug.as_str()), ("Untitled task 000001", "untitled-task-000001"));
    }

    #[test]
    fn a_failed_save_kills_the_session_it_started() {
        let (mem, tmux) = (Mem { fail_insert: true, ..Mem::default() }, FakeTmux::default());
        assert_eq!(make(&mem, &tmux).create_task(&input("/w/p")), Err(AppError::Storage));
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-p"]);
    }

    #[test]
    fn rename_works_by_short_id_and_changes_the_title_and_time() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        app.create_task(&input("/w/p")).unwrap();
        let done = app.rename_task(" 000001 ", " New title ").unwrap();
        assert_eq!(done.title, "New title");
        assert_eq!(app.get_task("new title").unwrap().title, "New title");
    }

    #[test]
    fn selector_errors_map_to_not_found_ambiguous_and_invalid() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        app.create_task(&input("/w/shared one")).unwrap();
        app.create_task(&input("/w/other")).unwrap();
        assert_eq!(app.get_task("zzz"), Err(AppError::NotFound));
        assert_eq!(app.get_task("0000"), Err(AppError::Ambiguous));
        assert!(matches!(app.get_task(" "), Err(AppError::InvalidInput(_))));
        assert!(matches!(app.rename_task("other", " "), Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn list_hides_finished_tasks_unless_all() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = make(&mem, &tmux);
        app.create_task(&input("/w/a")).unwrap();
        app.create_task(&input("/w/b")).unwrap();
        mem.rows.lock().unwrap()[1].lifecycle = Lifecycle::Done;
        assert_eq!(app.list_tasks(false).unwrap().len(), 1);
        assert_eq!(app.list_tasks(true).unwrap().len(), 2);
    }

    const NAME: &str = "lb-000001-p";

    /// One task in `mem` with the given states. Returns its runtime id.
    fn seed(mem: &Mem, runtime: Runtime, turn: Turn) -> RuntimeId {
        make(mem, &FakeTmux::default()).create_task(&input("/w/p")).unwrap();
        mem.rows.lock().unwrap()[0].runtime = runtime;
        mem.rows.lock().unwrap()[0].turn = turn;
        mem.rows.lock().unwrap()[0].runtime_id.clone().unwrap()
    }

    fn with_sessions(mem: &Mem, existing: &[&str]) -> (Tasks, FakeTmux) {
        let tmux = FakeTmux { existing: existing.iter().map(|s| (*s).to_owned()).collect(), ..FakeTmux::default() };
        (make(mem, &tmux), tmux)
    }

    fn nothing_started_or_killed(tmux: &FakeTmux) -> bool {
        tmux.created.lock().unwrap().is_empty() && tmux.killed.lock().unwrap().is_empty()
    }

    #[test]
    fn attach_returns_a_live_session_and_starts_nothing() {
        let mem = Mem::default();
        let old = seed(&mem, Runtime::Live, Turn::Waiting);
        let (app, tmux) = with_sessions(&mem, &[NAME]);
        let got = app.attach_task("000001", false).unwrap();
        assert_eq!((got.runtime_id, got.resumed), (old, false));
        assert!(nothing_started_or_killed(&tmux));
    }

    #[test]
    fn attach_never_kills_a_starting_or_live_session() {
        for runtime in [Runtime::Starting, Runtime::Live] {
            let mem = Mem::default();
            seed(&mem, runtime, Turn::New);
            let (app, tmux) = with_sessions(&mem, &[NAME]);
            assert!(!app.attach_task("000001", false).unwrap().resumed, "{runtime}");
            assert!(nothing_started_or_killed(&tmux), "{runtime}");
        }
    }

    #[test]
    fn attach_resumes_with_resume_once_claude_started_and_keeps_the_turn() {
        let mem = Mem::default();
        let old = seed(&mem, Runtime::Paused, Turn::Waiting);
        mem.rows.lock().unwrap()[0].claude_started = true;
        let (app, tmux) = with_sessions(&mem, &[]);
        let got = app.attach_task("000001", false).unwrap();
        assert!(got.resumed);
        assert_ne!(got.runtime_id, old);
        let spec = tmux.created.lock().unwrap()[0].clone();
        let at = spec.command.iter().position(|w| w == "--resume").unwrap();
        assert_eq!(spec.command[at + 1], row(&mem, 0).claude_session_id.as_str());
        assert!(!spec.command.iter().any(|w| w == "--session-id"));
        assert!(spec.env.contains(&("LOBSTAH_RUNTIME_ID".to_owned(), got.runtime_id.to_string())));
        let after = row(&mem, 0);
        assert_eq!(
            (after.runtime, after.turn, after.runtime_id),
            (Runtime::Starting, Turn::Waiting, Some(got.runtime_id))
        );
        assert!(tmux.killed.lock().unwrap().is_empty());
    }

    #[test]
    fn attach_uses_the_session_id_flag_when_claude_never_started() {
        let mem = Mem::default();
        seed(&mem, Runtime::Paused, Turn::New);
        let (app, tmux) = with_sessions(&mem, &[]);
        app.attach_task("000001", false).unwrap();
        let spec = tmux.created.lock().unwrap()[0].clone();
        assert!(spec.command.iter().any(|w| w == "--session-id"));
        assert!(!spec.command.iter().any(|w| w == "--resume"));
    }

    #[test]
    fn attach_replaces_a_stale_session_by_its_exact_name() {
        let mem = Mem::default();
        seed(&mem, Runtime::Paused, Turn::Waiting);
        let (app, tmux) = with_sessions(&mem, &[NAME]);
        assert!(app.attach_task("000001", false).unwrap().resumed);
        assert_eq!(
            *tmux.calls.lock().unwrap(),
            [format!("has:{NAME}"), format!("kill:{NAME}"), format!("create:{NAME}")]
        );
    }

    #[test]
    fn a_recorded_live_runtime_whose_session_is_gone_resumes_without_a_kill() {
        let mem = Mem::default();
        seed(&mem, Runtime::Live, Turn::Waiting);
        let (app, tmux) = with_sessions(&mem, &[]);
        assert!(app.attach_task("000001", false).unwrap().resumed);
        assert_eq!(*tmux.calls.lock().unwrap(), [format!("has:{NAME}"), format!("create:{NAME}")]);
    }

    #[test]
    fn attach_refuses_a_done_task_without_reopen_and_resumes_it_with_reopen() {
        let mem = Mem::default();
        seed(&mem, Runtime::None, Turn::Waiting);
        mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done;
        let (app, tmux) = with_sessions(&mem, &[]);
        assert_eq!(app.attach_task("000001", false), Err(AppError::TaskDone));
        assert!(tmux.calls.lock().unwrap().is_empty());
        assert!(app.attach_task("000001", true).unwrap().resumed);
        assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Open);
    }

    #[test]
    fn attach_with_reopen_leaves_a_done_task_done_when_tmux_fails() {
        let mem = Mem::default();
        seed(&mem, Runtime::None, Turn::Waiting);
        mem.rows.lock().unwrap()[0].lifecycle = Lifecycle::Done;
        let tmux = FakeTmux { reject_names: true, ..FakeTmux::default() };
        assert!(make(&mem, &tmux).attach_task("000001", true).is_err());
        assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Done);
    }

    #[test]
    fn attach_refuses_interrupted_work_and_changes_nothing() {
        let mem = Mem::default();
        seed(&mem, Runtime::Interrupted, Turn::Working);
        mem.rows.lock().unwrap()[0].recovery = Recovery::InterruptedWork;
        let (app, tmux) = with_sessions(&mem, &[NAME]);
        assert_eq!(app.attach_task("000001", false), Err(AppError::RecoveryRequired));
        assert!(tmux.calls.lock().unwrap().is_empty());
        assert_eq!(row(&mem, 0).runtime, Runtime::Interrupted);
    }

    #[test]
    fn a_tmux_failure_fails_attach_and_kills_nothing() {
        let mem = Mem::default();
        seed(&mem, Runtime::Paused, Turn::Waiting);
        let tmux = FakeTmux { reject_names: true, ..FakeTmux::default() };
        assert!(make(&mem, &tmux).attach_task("000001", false).is_err());
        assert!(nothing_started_or_killed(&tmux));
        assert_eq!(row(&mem, 0).runtime, Runtime::Paused);
    }

    #[test]
    fn a_late_exit_report_from_a_replaced_runtime_changes_nothing() {
        let mem = Mem::default();
        let old = seed(&mem, Runtime::Paused, Turn::Waiting);
        let (app, _) = with_sessions(&mem, &[]);
        app.attach_task("000001", false).unwrap();
        let id = row(&mem, 0).id;
        assert_eq!(app.runtime_exited(&id, &old, ExitStatus::Failure), Err(AppError::NotFound));
        assert_eq!(row(&mem, 0).runtime, Runtime::Starting);
    }

    #[test]
    fn runtime_started_marks_claude_started_for_the_current_runtime_only() {
        let mem = Mem::default();
        let current = seed(&mem, Runtime::Starting, Turn::New);
        let (app, _) = with_sessions(&mem, &[]);
        let id = row(&mem, 0).id;
        assert_eq!(app.runtime_started(&id, &unknown_runtime()), Err(AppError::NotFound));
        assert!(!row(&mem, 0).claude_started);
        app.runtime_started(&id, &current).unwrap();
        assert!(row(&mem, 0).claude_started);
    }

    #[test]
    fn the_boot_check_keeps_a_live_session_and_classifies_a_lost_one() {
        let mem = Mem::default();
        drop(two(&mem, &FakeTmux::default()));
        for (index, turn) in [(0, Turn::Working), (1, Turn::Waiting)] {
            mem.rows.lock().unwrap()[index].runtime = Runtime::Live;
            mem.rows.lock().unwrap()[index].turn = turn;
        }
        let (kept, lost) = (row(&mem, 1).tmux_session.to_string(), row(&mem, 0).tmux_session.to_string());
        let (app, tmux) = with_sessions(&mem, &[kept.as_str()]);
        app.reconcile_boot();
        let (a, b) = (row(&mem, 0), row(&mem, 1));
        assert_eq!((a.runtime, a.recovery), (Runtime::Interrupted, Recovery::InterruptedWork));
        assert_eq!((b.runtime, b.recovery), (Runtime::Live, Recovery::None));
        assert_eq!(*tmux.calls.lock().unwrap(), [format!("has:{lost}"), format!("has:{kept}")]);
        assert!(nothing_started_or_killed(&tmux));
    }

    #[test]
    fn the_boot_check_pauses_a_lost_idle_task_as_resumable() {
        let mem = Mem::default();
        seed(&mem, Runtime::Starting, Turn::New);
        let (app, _) = with_sessions(&mem, &[]);
        app.reconcile_boot();
        assert_eq!((row(&mem, 0).runtime, row(&mem, 0).recovery), (Runtime::Paused, Recovery::Resumable));
    }

    #[test]
    fn the_boot_check_changes_nothing_when_tmux_cannot_run() {
        let mem = Mem::default();
        seed(&mem, Runtime::Live, Turn::Working);
        let tmux = FakeTmux { reject_names: true, ..FakeTmux::default() };
        make(&mem, &tmux).reconcile_boot();
        assert_eq!((row(&mem, 0).runtime, row(&mem, 0).recovery), (Runtime::Live, Recovery::None));
    }

    fn two(mem: &Mem, tmux: &FakeTmux) -> Tasks {
        let app = make(mem, tmux);
        app.create_task(&input("/w/a")).unwrap();
        app.create_task(&input("/w/b")).unwrap();
        app
    }

    fn states(mem: &Mem) -> Vec<Lifecycle> {
        mem.rows.lock().unwrap().iter().map(|t| t.lifecycle).collect()
    }

    #[test]
    fn done_saves_the_state_and_kills_only_that_session() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        let moved = app.complete_task("000001", Force::No).unwrap();
        assert!(moved.changed);
        assert_eq!((moved.task.lifecycle, moved.task.updated_at.as_str()), (Lifecycle::Done, "2030-01-02T03:04:05Z"));
        assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Open]);
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a"]);
    }

    #[test]
    fn a_repeated_done_changes_nothing_and_kills_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        app.complete_task("000001", Force::No).unwrap();
        let again = app.complete_task("000001", Force::No).unwrap();
        assert!(!again.changed);
        assert_eq!(tmux.killed.lock().unwrap().len(), 1);
    }

    #[test]
    fn archive_works_from_open_and_done_and_repeats_quietly() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        app.complete_task("000001", Force::No).unwrap();
        assert!(app.archive_task("000001", Force::No).unwrap().changed);
        assert!(app.archive_task("000004", Force::No).unwrap().changed);
        assert!(!app.archive_task("000004", Force::No).unwrap().changed);
        assert_eq!(states(&mem), [Lifecycle::Archived, Lifecycle::Archived]);
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a", "lb-000001-a", "lb-000004-b"]);
    }

    #[test]
    fn reopen_works_from_done_and_archived_and_never_kills() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        assert!(!app.reopen_task("000001").unwrap().changed);
        app.complete_task("000001", Force::No).unwrap();
        app.archive_task("000004", Force::No).unwrap();
        let kills = tmux.killed.lock().unwrap().len();
        assert!(app.reopen_task("000001").unwrap().changed);
        assert!(app.reopen_task("000004").unwrap().changed);
        assert_eq!(states(&mem), [Lifecycle::Open, Lifecycle::Open]);
        assert_eq!(tmux.killed.lock().unwrap().len(), kills);
    }

    #[test]
    fn done_on_an_archived_task_is_an_invalid_transition_and_changes_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        app.archive_task("000001", Force::No).unwrap();
        assert_eq!(app.complete_task("000001", Force::No), Err(AppError::InvalidTransition));
        assert_eq!(states(&mem)[0], Lifecycle::Archived);
        assert_eq!(tmux.killed.lock().unwrap().len(), 1);
    }

    #[test]
    fn lifecycle_actions_use_the_selector_errors() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        let before = tmux.calls.lock().unwrap().len();
        assert_eq!(app.complete_task("zzz", Force::No), Err(AppError::NotFound));
        assert_eq!(app.archive_task("0000", Force::No), Err(AppError::Ambiguous));
        assert!(matches!(app.reopen_task(" "), Err(AppError::InvalidInput(_))));
        assert_eq!(tmux.calls.lock().unwrap().len(), before);
    }

    #[test]
    fn an_unconfirmed_delete_is_a_preview_and_touches_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        tmux.calls.lock().unwrap().clear();
        let Ok(Deleted::Preview(task)) = app.delete_task("000001", false, Force::No) else { panic!("not a preview") };
        assert_eq!(task.tmux_session.as_str(), "lb-000001-a");
        assert_eq!(mem.rows.lock().unwrap().len(), 2);
        assert!(tmux.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_confirmed_delete_kills_the_exact_session_and_removes_only_that_task() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        assert!(matches!(app.delete_task("000004", true, Force::No), Ok(Deleted::Removed(_))));
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000004-b"]);
        let left: Vec<String> = mem.rows.lock().unwrap().iter().map(|t| t.slug.clone()).collect();
        assert_eq!(left, ["a"]);
    }

    #[test]
    fn delete_works_when_the_session_is_already_gone() {
        let (mem, tmux) = (Mem::default(), FakeTmux { kill_fails: true, ..FakeTmux::default() });
        let app = two(&mem, &tmux);
        assert!(matches!(app.delete_task("000001", true, Force::No), Ok(Deleted::Removed(_))));
        assert_eq!(mem.rows.lock().unwrap().len(), 1);
    }

    #[test]
    fn delete_keeps_the_task_when_a_live_session_cannot_be_killed() {
        let mem = Mem::default();
        two(&mem, &FakeTmux::default());
        let tmux = FakeTmux { kill_fails: true, existing: vec!["lb-000001-a".to_owned()], ..FakeTmux::default() };
        let app = make(&mem, &tmux);
        assert_eq!(app.delete_task("000001", true, Force::No), Err(AppError::Runtime));
        assert_eq!(mem.rows.lock().unwrap().len(), 2);
    }

    fn set_turn(mem: &Mem, index: usize, turn: Turn) {
        mem.rows.lock().unwrap()[index].turn = turn;
    }

    fn row(mem: &Mem, index: usize) -> TaskRecord {
        mem.rows.lock().unwrap()[index].clone()
    }

    #[test]
    fn the_fake_store_reports_not_found_for_a_missing_delete() {
        assert_eq!(Mem::default().delete(&unknown_task()), Err(AppError::NotFound));
    }

    #[test]
    fn done_and_archive_on_a_working_task_are_refused_without_force() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        set_turn(&mem, 0, Turn::Working);
        assert_eq!(app.complete_task("000001", Force::No), Err(AppError::Working));
        assert_eq!(app.archive_task("000001", Force::No), Err(AppError::Working));
        assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Open);
        assert!(tmux.killed.lock().unwrap().is_empty());
    }

    #[test]
    fn done_and_archive_on_a_working_task_run_with_force() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        set_turn(&mem, 0, Turn::Working);
        set_turn(&mem, 1, Turn::Working);
        assert!(app.complete_task("000001", Force::Yes).unwrap().changed);
        assert!(app.archive_task("000004", Force::Yes).unwrap().changed);
        assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Archived]);
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a", "lb-000004-b"]);
    }

    #[test]
    fn a_task_that_is_not_working_needs_no_force() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        for turn in [Turn::New, Turn::Waiting, Turn::Question, Turn::Permission, Turn::Error] {
            set_turn(&mem, 0, turn);
            assert!(matches!(app.delete_task("000001", false, Force::No), Ok(Deleted::Preview(_))), "{turn}");
        }
        set_turn(&mem, 0, Turn::Waiting);
        assert!(app.complete_task("000001", Force::No).unwrap().changed);
    }

    #[test]
    fn a_confirmed_delete_of_a_working_task_needs_force_and_a_preview_does_not() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        set_turn(&mem, 0, Turn::Working);
        assert!(matches!(app.delete_task("000001", false, Force::No), Ok(Deleted::Preview(_))));
        assert_eq!(app.delete_task("000001", true, Force::No), Err(AppError::Working));
        assert_eq!((mem.rows.lock().unwrap().len(), tmux.killed.lock().unwrap().len()), (2, 0));
        assert!(matches!(app.delete_task("000001", true, Force::Yes), Ok(Deleted::Removed(_))));
        assert_eq!(mem.rows.lock().unwrap().len(), 1);
    }

    #[test]
    fn done_and_archive_set_the_runtime_to_none_and_reopen_keeps_it() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        assert_eq!(row(&mem, 0).runtime, Runtime::Starting);
        assert_eq!(app.complete_task("000001", Force::No).unwrap().task.runtime, Runtime::None);
        assert_eq!(app.archive_task("000004", Force::No).unwrap().task.runtime, Runtime::None);
        assert_eq!((row(&mem, 0).runtime, row(&mem, 1).runtime), (Runtime::None, Runtime::None));
        assert_eq!(app.reopen_task("000001").unwrap().task.runtime, Runtime::None);
        assert_eq!(row(&mem, 0).runtime, Runtime::None);
    }

    #[test]
    fn a_failed_kill_still_saves_the_state_and_succeeds() {
        let mem = Mem::default();
        two(&mem, &FakeTmux::default());
        let tmux = FakeTmux { kill_fails: true, ..FakeTmux::default() };
        let app = make(&mem, &tmux);
        assert!(app.complete_task("000001", Force::No).unwrap().changed);
        assert!(app.archive_task("000004", Force::No).unwrap().changed);
        assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Archived]);
        assert_eq!((row(&mem, 0).runtime, row(&mem, 1).runtime), (Runtime::None, Runtime::None));
        assert_eq!(tmux.killed.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_stored_name_that_fails_the_name_check_makes_no_tmux_call() {
        let mem = Mem::default();
        two(&mem, &FakeTmux::default());
        let tmux = FakeTmux { reject_names: true, ..FakeTmux::default() };
        let app = make(&mem, &tmux);
        assert!(app.complete_task("000001", Force::No).unwrap().changed);
        assert!(app.archive_task("000004", Force::No).unwrap().changed);
        assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Archived]);
        assert!(matches!(app.delete_task("000001", true, Force::No), Err(AppError::InvalidInput(_))));
        assert_eq!(mem.rows.lock().unwrap().len(), 2);
        assert!(tmux.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn lifecycle_actions_on_different_tasks_never_overlap() {
        let mem = Mem::default();
        two(&mem, &FakeTmux::default());
        let tmux = FakeTmux { kill_delay: std::time::Duration::from_millis(150), ..FakeTmux::default() };
        let app = make(&mem, &tmux);
        std::thread::scope(|s| {
            s.spawn(|| app.complete_task("000001", Force::No));
            s.spawn(|| app.archive_task("000004", Force::No));
        });
        assert_eq!(tmux.killed.lock().unwrap().len(), 2);
        assert_eq!(tmux.max_in_flight.load(Ordering::SeqCst), 1, "two actions ran at the same time");
    }

    fn live(mem: &Mem, index: usize, turn: Turn) {
        let mut rows = mem.rows.lock().unwrap(); // no-mut: edited in place
        (rows[index].runtime, rows[index].turn) = (Runtime::Live, turn);
    }

    fn exit_of(app: &Tasks, mem: &Mem, index: usize, status: ExitStatus) -> Result<(), AppError> {
        let r = row(mem, index);
        app.runtime_exited(&r.id, r.runtime_id.as_ref().unwrap(), status)
    }

    #[test]
    fn a_clean_exit_marks_the_task_done_without_killing_anything() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        live(&mem, 0, Turn::Working);
        exit_of(&app, &mem, 0, ExitStatus::Success).unwrap();
        let end = row(&mem, 0);
        assert_eq!((end.lifecycle, end.runtime, end.turn), (Lifecycle::Done, Runtime::None, Turn::Waiting));
        assert_eq!(row(&mem, 1).runtime, Runtime::Starting);
        assert!(tmux.killed.lock().unwrap().is_empty());
    }

    #[test]
    fn a_failing_exit_keeps_the_task_open_and_ends_the_runtime() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        live(&mem, 0, Turn::Working);
        exit_of(&app, &mem, 0, ExitStatus::Failure).unwrap();
        let end = row(&mem, 0);
        assert_eq!((end.lifecycle, end.runtime, end.turn), (Lifecycle::Open, Runtime::None, Turn::Waiting));
    }

    #[test]
    fn a_repeated_exit_report_changes_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        exit_of(&app, &mem, 0, ExitStatus::Failure).unwrap();
        let before = row(&mem, 0);
        exit_of(&app, &mem, 0, ExitStatus::Success).unwrap();
        assert_eq!(row(&mem, 0), before);
    }

    #[test]
    fn an_exit_report_never_overrides_a_stop_or_a_done() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        app.stop_task("000001").unwrap();
        exit_of(&app, &mem, 0, ExitStatus::Success).unwrap();
        assert_eq!((row(&mem, 0).lifecycle, row(&mem, 0).runtime), (Lifecycle::Open, Runtime::Paused));
        app.archive_task("000004", Force::No).unwrap();
        exit_of(&app, &mem, 1, ExitStatus::Success).unwrap();
        assert_eq!((row(&mem, 1).lifecycle, row(&mem, 1).runtime), (Lifecycle::Archived, Runtime::None));
    }

    #[test]
    fn an_exit_report_with_another_runtime_id_is_not_found() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        let id = row(&mem, 0).id;
        assert_eq!(app.runtime_exited(&id, &unknown_runtime(), ExitStatus::Success), Err(AppError::NotFound));
        assert_eq!(app.runtime_started(&id, &unknown_runtime()), Err(AppError::NotFound));
        let r = row(&mem, 0);
        assert_eq!(app.runtime_started(&r.id, r.runtime_id.as_ref().unwrap()), Ok(()));
    }

    #[test]
    fn stop_pauses_the_runtime_ends_the_turn_and_kills_only_that_session() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        live(&mem, 0, Turn::Working);
        let stopped = app.stop_task("000001").unwrap();
        assert_eq!(
            (stopped.lifecycle, stopped.runtime, stopped.turn),
            (Lifecycle::Open, Runtime::Paused, Turn::Waiting)
        );
        assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::Paused, Turn::Waiting));
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a"]);
        assert_eq!(row(&mem, 1).runtime, Runtime::Starting);
    }

    #[test]
    fn a_repeated_stop_succeeds_even_when_the_kill_fails() {
        let mem = Mem::default();
        two(&mem, &FakeTmux::default());
        let tmux = FakeTmux { kill_fails: true, ..FakeTmux::default() };
        let app = make(&mem, &tmux);
        app.stop_task("000001").unwrap();
        assert_eq!(app.stop_task("000001").unwrap().runtime, Runtime::Paused);
        app.complete_task("000004", Force::No).unwrap();
        assert_eq!(app.stop_task("000004").unwrap().runtime, Runtime::None);
    }

    #[test]
    fn a_session_is_alive_only_for_an_open_task_with_an_expected_runtime() {
        let mem = Mem::default();
        two(&mem, &FakeTmux::default());
        let tmux = FakeTmux { existing: vec!["lb-000001-a".to_owned()], ..FakeTmux::default() };
        let app = make(&mem, &tmux);
        assert!(app.session_alive(&row(&mem, 0)));
        assert!(!app.session_alive(&row(&mem, 1)));
        app.stop_task("000001").unwrap();
        assert!(!app.session_alive(&row(&mem, 0)));
    }

    fn unknown_task() -> TaskId {
        TaskId::from_bytes([7; 16])
    }

    fn unknown_runtime() -> RuntimeId {
        RuntimeId::from_bytes([7; 16])
    }

    fn event(name: &str, session: Option<&ClaudeSessionId>) -> HookEvent {
        HookEvent { name: name.to_owned(), session_id: session.cloned() }
    }

    fn session_of(mem: &Mem, index: usize) -> ClaudeSessionId {
        row(mem, index).claude_session_id
    }

    #[test]
    fn session_start_makes_the_runtime_live_and_a_prompt_and_stop_move_the_turn() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        let (id, sid) = (row(&mem, 0).id, session_of(&mem, 0));
        app.hook_event(Some(&id), None, &event("SessionStart", Some(&sid))).unwrap();
        assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::Live, Turn::New));
        app.hook_event(Some(&id), None, &event("UserPromptSubmit", Some(&sid))).unwrap();
        assert_eq!(row(&mem, 0).turn, Turn::Working);
        app.hook_event(Some(&id), None, &event("Stop", Some(&sid))).unwrap();
        assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::Live, Turn::Waiting));
        assert_eq!(row(&mem, 0).updated_at, "2030-01-02T03:04:05Z");
        assert_eq!((row(&mem, 1).runtime, row(&mem, 1).turn), (Runtime::Starting, Turn::New));
    }

    #[test]
    fn ignored_events_succeed_and_change_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        let (id, sid) = (row(&mem, 0).id, session_of(&mem, 0));
        let before = row(&mem, 0);
        assert_eq!(app.hook_event(Some(&id), None, &event("UserPromptSubmit", Some(&sid))), Ok(()));
        assert_eq!(app.hook_event(Some(&id), None, &event("Stop", Some(&sid))), Ok(()));
        assert_eq!(app.hook_event(Some(&id), None, &event("PreToolUse", Some(&sid))), Ok(()));
        assert_eq!(
            app.hook_event(Some(&id), None, &event("SessionStart", Some(&ClaudeSessionId::from_bytes([9; 16])))),
            Ok(())
        );
        assert_eq!(row(&mem, 0), before);
    }

    #[test]
    fn a_hook_for_an_unknown_task_is_not_found() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        assert_eq!(
            app.hook_event(Some(&unknown_task()), Some(&unknown_runtime()), &event("Stop", None)),
            Err(AppError::NotFound)
        );
        assert_eq!(app.hook_event(None, None, &event("Stop", None)), Err(AppError::NotFound));
    }

    #[test]
    fn a_hook_finds_its_task_by_id_then_runtime_id_then_session_id() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        let (first, second) = (row(&mem, 0), row(&mem, 1));
        app.hook_event(
            Some(&first.id),
            second.runtime_id.as_ref(),
            &event("SessionStart", Some(&first.claude_session_id)),
        )
        .unwrap();
        assert_eq!((row(&mem, 0).runtime, row(&mem, 1).runtime), (Runtime::Live, Runtime::Starting));
        app.hook_event(
            Some(&unknown_task()),
            second.runtime_id.as_ref(),
            &event("SessionStart", Some(&second.claude_session_id)),
        )
        .unwrap();
        assert_eq!(row(&mem, 1).runtime, Runtime::Live);
        let third = row(&mem, 0);
        app.hook_event(
            Some(&unknown_task()),
            Some(&unknown_runtime()),
            &event("UserPromptSubmit", Some(&third.claude_session_id)),
        )
        .unwrap();
        assert_eq!(row(&mem, 0).turn, Turn::Working);
    }

    #[test]
    fn a_hook_after_done_changes_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        let (id, sid) = (row(&mem, 0).id, session_of(&mem, 0));
        app.complete_task("000001", Force::No).unwrap();
        app.hook_event(Some(&id), None, &event("SessionStart", Some(&sid))).unwrap();
        assert_eq!((row(&mem, 0).lifecycle, row(&mem, 0).runtime), (Lifecycle::Done, Runtime::None));
    }

    fn stale(mem: &Mem, index: usize) {
        let mut rows = mem.rows.lock().unwrap(); // no-mut: edited in place
        (rows[index].runtime, rows[index].turn) = (Runtime::None, Turn::Working);
    }

    #[test]
    fn a_forced_done_or_archive_ends_the_turn_so_later_actions_need_no_force() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        set_turn(&mem, 0, Turn::Working);
        set_turn(&mem, 1, Turn::Working);
        assert_eq!(app.complete_task("000001", Force::Yes).unwrap().task.turn, Turn::Waiting);
        assert!(app.archive_task("000001", Force::No).unwrap().changed);
        assert!(app.archive_task("000004", Force::Yes).unwrap().changed);
        assert_eq!((row(&mem, 0).runtime, row(&mem, 0).turn), (Runtime::None, Turn::Waiting));
        assert_eq!((row(&mem, 1).runtime, row(&mem, 1).turn), (Runtime::None, Turn::Waiting));
    }

    #[test]
    fn done_after_a_forced_done_and_reopen_needs_no_force() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        set_turn(&mem, 0, Turn::Working);
        app.complete_task("000001", Force::Yes).unwrap();
        app.reopen_task("000001").unwrap();
        assert!(app.complete_task("000001", Force::No).unwrap().changed);
        assert_eq!(row(&mem, 0).lifecycle, Lifecycle::Done);
    }

    #[test]
    fn a_stale_working_turn_without_a_runtime_never_needs_force() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        stale(&mem, 0);
        stale(&mem, 1);
        assert!(app.complete_task("000001", Force::No).unwrap().changed);
        assert!(matches!(app.delete_task("000004", true, Force::No), Ok(Deleted::Removed(_))));
        assert_eq!(mem.rows.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_hook_event_and_done_on_one_task_end_in_one_consistent_order() {
        let mem = Mem { states_delay: std::time::Duration::from_millis(150), ..Mem::default() };
        let tmux = FakeTmux { kill_delay: std::time::Duration::from_millis(50), ..FakeTmux::default() };
        let app = two(&mem, &tmux);
        mem.rows.lock().unwrap()[0].runtime = Runtime::Live;
        set_turn(&mem, 0, Turn::Waiting);
        let (id, sid) = (row(&mem, 0).id, session_of(&mem, 0));
        std::thread::scope(|s| {
            s.spawn(|| app.hook_event(Some(&id), None, &event("UserPromptSubmit", Some(&sid))));
            std::thread::sleep(std::time::Duration::from_millis(40));
            s.spawn(|| app.complete_task("000001", Force::No));
        });
        let end = row(&mem, 0);
        let got = (end.lifecycle, end.runtime, end.turn);
        let hook_first = (Lifecycle::Open, Runtime::Live, Turn::Working);
        let done_first = (Lifecycle::Done, Runtime::None, Turn::Waiting);
        assert!(got == hook_first || got == done_first, "{got:?}");
    }
}
