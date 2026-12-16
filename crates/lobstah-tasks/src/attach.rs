//! Attach, resume and the boot check.

use crate::errors::AppError;
use crate::launch::split_prompt;
use crate::ports::{Attached, RuntimeInfo, SessionSpec, TaskRecord};
use crate::tasks::{Tasks, check_cwd, check_launch};
use lobstah_core::ids::RuntimeId;
use lobstah_core::state::{AttachFacts, AttachPlan, ClaudeArg, Recovery, Refusal, Runtime, classify_lost, plan_attach};
use lobstah_core::task::Lifecycle;

impl Tasks {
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
        self.attach_locked(selector, reopen)
    }

    /// The attach step. The caller holds the lock.
    pub(crate) fn attach_locked(&self, selector: &str, reopen: bool) -> Result<Attached, AppError> {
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
            AttachPlan::Resume { claude, stale_session } => self.resume(&task, claude, stale_session, Recovery::None),
        }?;
        if reopening {
            self.store.set_lifecycle(&task.id, Lifecycle::Open, &task.updated_at)?;
        }
        Ok(attached)
    }

    /// Starts a new runtime for the task in a session of the same name. The caller holds the lock.
    /// It appends the option part of the stored launch arguments after re-checking all of them, and saves `recovery`.
    pub(crate) fn resume(
        &self,
        task: &TaskRecord,
        claude: ClaudeArg,
        stale_session: bool,
        recovery: Recovery,
    ) -> Result<Attached, AppError> {
        check_cwd(&task.cwd)?;
        check_launch(&[&self.launch.exe, &self.launch.claude_path, &self.launch.settings_path])?;
        // The first prompt was sent by the first launch. A resume reuses the options only,
        // so a `#` in that prompt must not block the resume.
        let (options, _first_prompt) = split_prompt(&task.launch_args);
        let checked: Vec<&str> = options.iter().map(String::as_str).collect();
        check_launch(&checked)?;
        let runtime_id = RuntimeId::from_bytes(self.ids.uuid_bytes());
        let flag = match claude {
            ClaudeArg::Resume => "--resume",
            ClaudeArg::SessionId => "--session-id",
        };
        let spec = SessionSpec {
            name: task.tmux_session.clone(),
            cwd: task.cwd.clone(),
            env: self.session_env(&task.id, &runtime_id),
            command: self.wrapper_command(&task.id, &runtime_id, (flag, &task.claude_session_id), &options),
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
            recovery,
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
                    let now = self.clock.now();
                    if self.store.set_runtime(&task.id, &info, &now).is_ok() {
                        self.close_turn_record(task, None, &now);
                    }
                }
                Err(_) => return,
            }
        }
    }
}
