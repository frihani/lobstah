//! Use cases and the port traits that adapters implement.

use std::fmt;
use std::sync::Mutex;

use lobstah_domain::naming::{self, Candidate, Selection};
use lobstah_domain::task::{Action, Lifecycle, transition};

/// A task as the use cases see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRecord {
    pub id: String,
    pub short_id: String,
    pub title: String,
    pub slug: String,
    pub origin: String,
    pub cwd: String,
    pub lifecycle: Lifecycle,
    pub runtime: String,
    pub turn: String,
    pub claude_session_id: String,
    pub tmux_session: String,
    /// RFC 3339 UTC.
    pub created_at: String,
    /// RFC 3339 UTC.
    pub updated_at: String,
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
    pub task_id: String,
    pub runtime_id: String,
    pub tmux_session: String,
}

/// A terminal session to start. The command is an argument vector, never a shell string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSpec {
    pub name: String,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub command: Vec<String>,
}

/// Fixed facts the launcher needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchConfig {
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
    fn set_title(&self, id: &str, title: &str, updated_at: &str) -> Result<(), AppError>;

    /// Sets the lifecycle of the task with exactly this id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn set_lifecycle(&self, id: &str, lifecycle: Lifecycle, updated_at: &str) -> Result<(), AppError>;

    /// Removes the task with exactly this id.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::NotFound`] or [`AppError::Storage`].
    fn delete(&self, id: &str) -> Result<(), AppError>;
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
    fn has_session(&self, name: &str) -> Result<bool, AppError>;

    /// Kills the session with exactly this name.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::Runtime`].
    fn kill_session(&self, name: &str) -> Result<(), AppError>;
}

/// The port for the current time.
pub trait Clock: Send + Sync {
    /// Now, as RFC 3339 UTC.
    fn now(&self) -> String;
}

/// The port for new random ids.
pub trait IdSource: Send + Sync {
    /// A new UUID v4 in text form.
    fn uuid(&self) -> String;
}

/// What a lifecycle action did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The task after the action.
    pub task: TaskRecord,
    /// False when the task was already in the target state.
    pub changed: bool,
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
    /// Held from the read of existing tasks to the insert, so two creations never pick one slug.
    creating: Mutex<()>,
}

impl Tasks {
    pub fn new(
        store: Box<dyn TaskStore>,
        tmux: Box<dyn Tmux>,
        clock: Box<dyn Clock>,
        ids: Box<dyn IdSource>,
        launch: LaunchConfig,
    ) -> Self {
        Self { store, tmux, clock, ids, launch, creating: Mutex::new(()) }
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
        check_launch(&[&self.launch.claude_path, &self.launch.settings_path])?;
        let _creating = self.creating.lock().map_err(|_| AppError::Storage)?;
        let existing = self.store.list()?;
        let id = (0..8)
            .map(|_| self.ids.uuid())
            .find(|id| {
                let short = naming::short_id(id);
                !existing.iter().any(|t| t.short_id == short)
            })
            .ok_or(AppError::Storage)?;
        let (runtime_id, claude_session_id) = (self.ids.uuid(), self.ids.uuid());
        let short_id = naming::short_id(&id);
        let part = cwd.rsplit('/').find(|part| !part.is_empty()).unwrap_or("");
        let cleaned = naming::clean_title(part);
        let title = if cleaned.is_empty() { naming::untitled(&short_id) } else { cleaned };
        let taken: Vec<&str> = existing.iter().map(|t| t.slug.as_str()).collect();
        let slug = naming::unique_slug(&naming::slug(&title, &short_id), &short_id, &taken);
        let tmux_session = naming::session_name(&short_id, &slug);
        let fixed = [
            self.launch.claude_path.as_str(),
            "--session-id",
            claude_session_id.as_str(),
            "--settings",
            self.launch.settings_path.as_str(),
        ];
        let command = fixed.iter().map(|s| (*s).to_owned()).chain(input.launch_args.iter().cloned()).collect();
        let env = vec![
            ("LOBSTAH_TASK_ID".to_owned(), id.clone()),
            ("LOBSTAH_RUNTIME_ID".to_owned(), runtime_id.clone()),
            ("LOBSTAH_SOCKET".to_owned(), self.launch.socket.clone()),
        ];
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
            runtime: "STARTING".to_owned(),
            turn: "NONE".to_owned(),
            claude_session_id,
            tmux_session: tmux_session.clone(),
            created_at: now.clone(),
            updated_at: now,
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
            all.iter().map(|t| Candidate { id: &t.id, slug: &t.slug, title: &t.title }).collect();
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

    /// Marks the task done and stops its session.
    ///
    /// # Errors
    ///
    /// Fails with [`AppError::InvalidTransition`] for an archived task, or with the lookup or store error.
    pub fn complete_task(&self, selector: &str) -> Result<Moved, AppError> {
        self.apply(selector, Action::MarkDone)
    }

    /// Archives the task and stops its session.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error.
    pub fn archive_task(&self, selector: &str) -> Result<Moved, AppError> {
        self.apply(selector, Action::Archive)
    }

    /// Moves a done or archived task back to open. The session is not started again.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error.
    pub fn reopen_task(&self, selector: &str) -> Result<Moved, AppError> {
        self.apply(selector, Action::Reopen)
    }

    fn apply(&self, selector: &str, action: Action) -> Result<Moved, AppError> {
        let task = self.get_task(selector)?;
        let outcome = transition(task.lifecycle, action).map_err(|_| AppError::InvalidTransition)?;
        let to = outcome.state();
        if to == task.lifecycle {
            return Ok(Moved { task, changed: false });
        }
        let now = self.clock.now();
        self.store.set_lifecycle(&task.id, to, &now)?;
        if action != Action::Reopen {
            // Best effort: the state change is saved, and the session may already be gone.
            let _ = self.tmux.kill_session(&task.tmux_session);
        }
        Ok(Moved { task: TaskRecord { lifecycle: to, updated_at: now, ..task }, changed: true })
    }

    /// Without `confirm`, returns the task and changes nothing. With it, kills the task's
    /// session by its exact stored name, then removes the task.
    ///
    /// # Errors
    ///
    /// Fails with the lookup or store error, and with [`AppError::Runtime`] when the
    /// session cannot be killed and still exists. The task is then kept.
    pub fn delete_task(&self, selector: &str, confirm: bool) -> Result<Deleted, AppError> {
        let task = self.get_task(selector)?;
        if !confirm {
            return Ok(Deleted::Preview(task));
        }
        if let Err(e) = self.tmux.kill_session(&task.tmux_session)
            && self.tmux.has_session(&task.tmux_session)?
        {
            return Err(e);
        }
        self.store.delete(&task.id)?;
        Ok(Deleted::Removed(task))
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

        fn set_title(&self, id: &str, title: &str, at: &str) -> Result<(), AppError> {
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
            let row = rows.iter_mut().find(|t| t.id == id).ok_or(AppError::NotFound)?;
            title.clone_into(&mut row.title);
            at.clone_into(&mut row.updated_at);
            Ok(())
        }

        fn set_lifecycle(&self, id: &str, lifecycle: Lifecycle, at: &str) -> Result<(), AppError> {
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: edited in place
            let row = rows.iter_mut().find(|t| t.id == id).ok_or(AppError::NotFound)?;
            row.lifecycle = lifecycle;
            at.clone_into(&mut row.updated_at);
            Ok(())
        }

        fn delete(&self, id: &str) -> Result<(), AppError> {
            let mut rows = self.rows.lock().map_err(|_| AppError::Storage)?; // no-mut: retain edits in place
            rows.retain(|t| t.id != id);
            Ok(())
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
            self.log(format!("create:{}", spec.name));
            std::thread::sleep(self.delay);
            if self.fail {
                return Err(AppError::Runtime);
            }
            self.created.lock().map_err(|_| AppError::Runtime)?.push(spec.clone());
            Ok(())
        }

        fn has_session(&self, name: &str) -> Result<bool, AppError> {
            self.log(format!("has:{name}"));
            Ok(self.existing.iter().any(|n| n == name))
        }

        fn kill_session(&self, name: &str) -> Result<(), AppError> {
            self.log(format!("kill:{name}"));
            self.killed.lock().map_err(|_| AppError::Runtime)?.push(name.to_owned());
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
        fn uuid(&self) -> String {
            let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
            format!("{n:06x}00-0000-4000-8000-000000000000")
        }
    }

    fn launch() -> LaunchConfig {
        LaunchConfig {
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
        assert_eq!(made.task_id, "00000100-0000-4000-8000-000000000000");
        assert_eq!(made.runtime_id, "00000200-0000-4000-8000-000000000000");
        assert_eq!(made.tmux_session, "lb-000001-my-proj");
        let spec = tmux.created.lock().unwrap()[0].clone();
        assert_eq!(spec.name, made.tmux_session);
        assert_eq!(spec.cwd, "/w/My Proj/");
        assert_eq!(
            spec.command,
            [
                "/bin/claude",
                "--session-id",
                "00000300-0000-4000-8000-000000000000",
                "--settings",
                "/cfg/claude-settings.json",
                "--x"
            ]
        );
        assert!(spec.env.contains(&("LOBSTAH_TASK_ID".to_owned(), made.task_id.clone())));
        assert!(spec.env.contains(&("LOBSTAH_RUNTIME_ID".to_owned(), made.runtime_id)));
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
        assert_eq!(second.tmux_session, "lb-000004-p-000004");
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
        let moved = app.complete_task("000001").unwrap();
        assert!(moved.changed);
        assert_eq!((moved.task.lifecycle, moved.task.updated_at.as_str()), (Lifecycle::Done, "2030-01-02T03:04:05Z"));
        assert_eq!(states(&mem), [Lifecycle::Done, Lifecycle::Open]);
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a"]);
    }

    #[test]
    fn a_repeated_done_changes_nothing_and_kills_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        app.complete_task("000001").unwrap();
        let again = app.complete_task("000001").unwrap();
        assert!(!again.changed);
        assert_eq!(tmux.killed.lock().unwrap().len(), 1);
    }

    #[test]
    fn archive_works_from_open_and_done_and_repeats_quietly() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        app.complete_task("000001").unwrap();
        assert!(app.archive_task("000001").unwrap().changed);
        assert!(app.archive_task("000004").unwrap().changed);
        assert!(!app.archive_task("000004").unwrap().changed);
        assert_eq!(states(&mem), [Lifecycle::Archived, Lifecycle::Archived]);
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-a", "lb-000001-a", "lb-000004-b"]);
    }

    #[test]
    fn reopen_works_from_done_and_archived_and_never_kills() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        assert!(!app.reopen_task("000001").unwrap().changed);
        app.complete_task("000001").unwrap();
        app.archive_task("000004").unwrap();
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
        app.archive_task("000001").unwrap();
        assert_eq!(app.complete_task("000001"), Err(AppError::InvalidTransition));
        assert_eq!(states(&mem)[0], Lifecycle::Archived);
        assert_eq!(tmux.killed.lock().unwrap().len(), 1);
    }

    #[test]
    fn lifecycle_actions_use_the_selector_errors() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        let before = tmux.calls.lock().unwrap().len();
        assert_eq!(app.complete_task("zzz"), Err(AppError::NotFound));
        assert_eq!(app.archive_task("0000"), Err(AppError::Ambiguous));
        assert!(matches!(app.reopen_task(" "), Err(AppError::InvalidInput(_))));
        assert_eq!(tmux.calls.lock().unwrap().len(), before);
    }

    #[test]
    fn an_unconfirmed_delete_is_a_preview_and_touches_nothing() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        tmux.calls.lock().unwrap().clear();
        let Ok(Deleted::Preview(task)) = app.delete_task("000001", false) else { panic!("not a preview") };
        assert_eq!(task.tmux_session, "lb-000001-a");
        assert_eq!(mem.rows.lock().unwrap().len(), 2);
        assert!(tmux.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_confirmed_delete_kills_the_exact_session_and_removes_only_that_task() {
        let (mem, tmux) = (Mem::default(), FakeTmux::default());
        let app = two(&mem, &tmux);
        assert!(matches!(app.delete_task("000004", true), Ok(Deleted::Removed(_))));
        assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000004-b"]);
        let left: Vec<String> = mem.rows.lock().unwrap().iter().map(|t| t.slug.clone()).collect();
        assert_eq!(left, ["a"]);
    }

    #[test]
    fn delete_works_when_the_session_is_already_gone() {
        let (mem, tmux) = (Mem::default(), FakeTmux { kill_fails: true, ..FakeTmux::default() });
        let app = two(&mem, &tmux);
        assert!(matches!(app.delete_task("000001", true), Ok(Deleted::Removed(_))));
        assert_eq!(mem.rows.lock().unwrap().len(), 1);
    }

    #[test]
    fn delete_keeps_the_task_when_a_live_session_cannot_be_killed() {
        let mem = Mem::default();
        two(&mem, &FakeTmux::default());
        let tmux = FakeTmux { kill_fails: true, existing: vec!["lb-000001-a".to_owned()], ..FakeTmux::default() };
        let app = make(&mem, &tmux);
        assert_eq!(app.delete_task("000001", true), Err(AppError::Runtime));
        assert_eq!(mem.rows.lock().unwrap().len(), 2);
    }
}
