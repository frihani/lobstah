//! Create, list, get and rename.

use crate::errors::AppError;
use crate::notify::phase_of;
use crate::ports::{Created, NewTask, SessionSpec, TaskRecord};
use crate::tasks::{Tasks, check_cwd, check_launch};
use lobstah_core::channel::Phase;
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, TaskId};
use lobstah_core::naming::{self, Candidate, Selection};
use lobstah_core::state::{Recovery, Runtime, Turn};
use lobstah_core::task::Lifecycle;

/// Whether the first prompt of a new task is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstPrompt {
    Queued,
    NotQueued,
}

impl Tasks {
    /// Creates a task and starts its terminal session. The title is the last part of the directory until the first prompt gives a better one.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for a directory that is empty, not absolute, or has a
    /// NUL, newline or `#`, or a launch argument with `#` or a flag Lobstah owns, [`AppError::Runtime`] when the session does not start, and [`AppError::Storage`] when the task is not saved. A session
    /// that was started is then killed by its exact name.
    pub fn create_task(&self, input: &NewTask) -> Result<Created, AppError> {
        let _changing = self.guard()?;
        self.create_locked(input, None)
    }

    /// Creates a task and queues its first prompt under one guard, so no hook runs between the two.
    /// It never pastes: the settled start delivery sends the prompt (see `delayed`). The text stays queued if the session never starts.
    /// When the task exists but the row is not written, the turn is ERROR and the task stays OPEN.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidInput`] for a bad source or text, and as `create_task`. Nothing exists after an error.
    pub fn create_with_prompt(
        &self,
        input: &NewTask,
        text: &str,
        source: &str,
    ) -> Result<(Created, FirstPrompt), AppError> {
        self.create_prompted(input, text, source, None)
    }

    /// As `create_with_prompt`, but the task takes over the existing topic `thread` of the chat, so no topic is created.
    /// The notifier binds the thread inside the guard, before any topic row is queued.
    ///
    /// # Errors
    ///
    /// As `create_with_prompt`.
    pub fn create_adopting(
        &self,
        input: &NewTask,
        text: &str,
        source: &str,
        thread: i64,
    ) -> Result<(Created, FirstPrompt), AppError> {
        self.create_prompted(input, text, source, Some(thread))
    }

    fn create_prompted(
        &self,
        input: &NewTask,
        text: &str,
        source: &str,
        adopt: Option<i64>,
    ) -> Result<(Created, FirstPrompt), AppError> {
        if !lobstah_core::input::source_ok(source) {
            return Err(AppError::InvalidInput("the source must be desktop, telegram, reminder or recovery"));
        }
        if !lobstah_core::input::text_ok(text, crate::turns::TURN_TEXT_MAX) {
            return Err(AppError::InvalidInput("the text is empty, too long or has a control character"));
        }
        let _changing = self.guard()?;
        let made = self.create_locked(input, adopt)?;
        let now = self.clock.now();
        let queued = self.store.queue_input(&made.task_id, text, source, &now, lobstah_core::input::QUEUE_MAX);
        if matches!(queued, Ok(Some(_))) {
            return Ok((made, FirstPrompt::Queued));
        }
        self.store.set_states(&made.task_id, Runtime::Starting, Turn::Error, &now).ok();
        Ok((made, FirstPrompt::NotQueued))
    }

    fn create_locked(&self, input: &NewTask, adopt: Option<i64>) -> Result<Created, AppError> {
        let cwd = input.cwd.as_str();
        check_cwd(cwd)?;
        let launch_args: Vec<&str> = input.launch_args.iter().map(String::as_str).collect();
        if let Some(why) = input.launch_args.iter().find_map(|a| crate::launch::owned_reason(a)) {
            return Err(AppError::InvalidInput(why));
        }
        check_launch(&launch_args)?;
        check_launch(&[&self.launch.exe, &self.launch.claude_path, &self.launch.settings_path])?;
        let existing = self.store.list()?;
        let id = (0..8)
            .map(|_| TaskId::from_bytes(self.ids.uuid_bytes()))
            .find(|id| {
                let short = naming::short_id(id);
                !existing.iter().any(|t| t.short_id == short)
            })
            .ok_or(AppError::Storage)?;
        let runtime_id = RuntimeId::from_bytes(self.ids.uuid_bytes());
        let (claude_session_id, session_flag) = match input.adopt_session_id.as_deref() {
            Some(text) => {
                let adopted = ClaudeSessionId::parse(text.trim())
                    .map_err(|_| AppError::InvalidInput("the id is not a Claude session id: expected a UUID"))?;
                if existing.iter().any(|t| t.claude_session_id == adopted) {
                    return Err(AppError::InvalidInput("a task already owns that Claude session"));
                }
                (adopted, "--resume")
            }
            None => (ClaudeSessionId::from_bytes(self.ids.uuid_bytes()), "--session-id"),
        };
        let short_id = naming::short_id(&id);
        let part = cwd.rsplit('/').find(|part| !part.is_empty()).unwrap_or("");
        let cleaned = naming::clean_title(part);
        let title = if cleaned.is_empty() { naming::untitled(short_id.as_str()) } else { cleaned };
        let taken: Vec<&str> = existing.iter().map(|t| t.slug.as_str()).collect();
        let slug = naming::unique_slug(&naming::slug(&title, short_id.as_str()), short_id.as_str(), &taken);
        let tmux_session = naming::session_name(&short_id, &slug)
            .map_err(|_| AppError::InvalidInput("the session name has a character tmux treats as special"))?;
        let command = self.wrapper_command(&id, &runtime_id, (session_flag, &claude_session_id), &input.launch_args);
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
            // An adopted Claude session already exists, so every relaunch must resume it.
            claude_started: input.adopt_session_id.is_some(),
            launch_args: input.launch_args.clone(),
        };
        if let Err(e) = self.store.insert_provisional(&record) {
            let _ = self.store.delete(&id);
            let _ = self.tmux.kill_session(&tmux_session);
            return Err(e);
        }
        match adopt {
            Some(thread) => self.notifier.surface_adopted(&id, thread, &record.title, Phase::Active),
            None => self.notifier.surface_changed(&id, &record.title, Phase::Active),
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
        let _changing = self.guard()?;
        let task = self.get_task(selector)?;
        self.rename_locked(&task, &title)
    }

    /// The rename step: the stored title, the folder and the topic follow. The caller holds the lock.
    pub(crate) fn rename_locked(&self, task: &TaskRecord, title: &str) -> Result<TaskRecord, AppError> {
        let renamed = self.retitle_locked(task, title)?;
        self.notifier.surface_changed(&task.id, &renamed.title, phase_of(task.lifecycle));
        Ok(renamed)
    }

    /// As `rename_locked`, with no topic notice: the caller notifies once. The caller holds the lock.
    pub(crate) fn retitle_locked(&self, task: &TaskRecord, title: &str) -> Result<TaskRecord, AppError> {
        let title = naming::clean_title(title);
        if title.is_empty() {
            return Err(AppError::InvalidInput("the title is empty"));
        }
        let now = self.clock.now();
        self.store.set_title(&task.id, &title, &now)?;
        self.rename_folder_of(task, &title);
        Ok(TaskRecord { title, updated_at: now, ..task.clone() })
    }
}
