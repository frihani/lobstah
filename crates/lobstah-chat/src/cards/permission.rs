//! The permission card: opened for the waiting hook, noted when Claude asks in the terminal, and read back as an outcome.
//!
//! The decision reaches Claude only through the waiting hook. No summary, command or path goes to a log.

use std::sync::Arc;

use lobstah_core::channel::button::Action;
use lobstah_core::channel::permission::{card_text, note_text};
use lobstah_core::ids::TaskId;
use lobstah_tasks::{NewInteraction, Opened, Outcome};

use super::{ALLOW_INDEX, ALLOW_LABEL, CardStore, DENY_INDEX, DENY_LABEL, Env, HOOK_SLACK_MS, Side};
use crate::fanout::Cards;

/// The switches of one channel.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// False means no interaction is opened and nothing is sent.
    pub enabled: bool,
    /// How long a card stays answerable, in milliseconds.
    pub expiry_ms: i64,
    /// Seconds of terminal presence that route a request to the terminal. Zero turns presence off.
    pub presence_window_s: i64,
}

/// The card flows of one channel: permission, question and plan.
pub struct Permission {
    pub(super) side: Arc<dyn Side>,
    pub(super) store: Arc<dyn CardStore>,
    pub(super) env: Env,
    pub(super) cfg: Config,
}

/// The two buttons, in order: `Allow once` then `Deny`. Empty when the channel cannot make an id, so no button shows.
#[must_use]
pub fn keyboard(side: &dyn Side, id: i64) -> String {
    let card = u64::try_from(id).unwrap_or(0);
    match (side.action(Action::Perm, card, ALLOW_INDEX), side.action(Action::Perm, card, DENY_INDEX)) {
        (Some(allow), Some(deny)) => side.keyboard(&[(ALLOW_LABEL, &allow), (DENY_LABEL, &deny)]),
        _ => String::new(),
    }
}

impl Permission {
    #[must_use]
    pub fn new(side: Arc<dyn Side>, store: Arc<dyn CardStore>, cfg: Config, env: Env) -> Self {
        Self { side, store, env, cfg }
    }

    pub(super) fn note(&self, line: &str) {
        (self.env.log)(&format!("{}: {line}", self.side.label()));
    }

    /// How long the waiting hook waits: the expiry and some slack, so it sees the expired state.
    pub(super) fn wait_ms(&self) -> u64 {
        u64::try_from(self.cfg.expiry_ms).unwrap_or(0).saturating_add(HOOK_SLACK_MS)
    }

    /// Runs `f` with the new interaction row of the task's place. `None` when the task has no place here.
    /// The row expires `ttl_ms` after now.
    pub(super) fn with_new<R>(
        &self,
        id: &TaskId,
        session: &str,
        ttl_ms: i64,
        f: impl FnOnce(&NewInteraction<'_>) -> R,
    ) -> Option<R> {
        let name = self.side.name();
        let at = self.store.surface_of(name, id.as_str())?;
        let (area, thread) = self.side.place(&at)?;
        let now_ms = (self.env.now_ms)();
        let new = NewInteraction {
            channel: name,
            task_id: id.as_str(),
            session_id: session,
            area: area.as_ref(),
            thread: thread.as_ref(),
            now_ms,
            expires_at: now_ms.saturating_add(ttl_ms),
        };
        Some(f(&new))
    }

    /// Opens the interaction and queues its card in one write. `None` when the task has no place or a write fails.
    fn open(&self, id: &TaskId, session: &str, tool: &str, detail: &str) -> Option<Opened> {
        if !self.cfg.enabled {
            return None;
        }
        let name = self.side.name();
        let at = self.store.surface_of(name, id.as_str())?;
        let (area, thread) = self.side.place(&at)?;
        let now_ms = (self.env.now_ms)();
        let expires_at = now_ms.saturating_add(self.cfg.expiry_ms);
        let new = NewInteraction {
            channel: name,
            task_id: id.as_str(),
            session_id: session,
            area: area.as_ref(),
            thread: thread.as_ref(),
            now_ms,
            expires_at,
        };
        let side = Arc::clone(&self.side);
        let made = self.store.open_permission(&new, &card_text(tool, detail), Box::new(move |n| keyboard(&*side, n)));
        let Ok(interaction) = made else {
            self.note(&format!("a permission card could not be queued for task {id}"));
            return None;
        };
        (self.env.wake)();
        let wait_ms = self.wait_ms();
        Some(Opened { id: interaction, wait_ms })
    }

    /// Records a request that Claude draws in the terminal and queues one note, with no buttons.
    fn terminal(&self, id: &TaskId, session: &str, tool: &str, detail: &str) {
        if !self.cfg.enabled {
            return;
        }
        let name = self.side.name();
        let Some((area, thread)) = self.store.surface_of(name, id.as_str()).and_then(|at| self.side.place(&at)) else {
            return;
        };
        let now_ms = (self.env.now_ms)();
        let new = NewInteraction {
            channel: name,
            task_id: id.as_str(),
            session_id: session,
            area: area.as_ref(),
            thread: thread.as_ref(),
            now_ms,
            expires_at: now_ms,
        };
        if self.store.note_permission(&new, &note_text(tool, detail)).is_ok() {
            (self.env.wake)();
        } else {
            self.note(&format!("a permission note could not be queued for task {id}"));
        }
    }

    /// Where the interaction stands. A pending row past its expiry becomes expired first.
    #[must_use]
    pub fn outcome(&self, id: i64) -> Outcome {
        let name = self.side.name();
        if self.store.expire(name, (self.env.now_ms)()).is_err() {
            return Outcome::NoDecision;
        }
        let Ok(Some(row)) = self.store.row(name, id) else { return Outcome::NoDecision };
        let answer = (row.state.as_str(), row.answer.as_deref());
        match (row.kind.as_str(), answer) {
            ("question", ("pending", _)) => Outcome::Pending,
            ("question", ("resolved", _)) => match self.store.choice_of(id) {
                Ok(Some(index)) => u32::try_from(index).map_or(Outcome::NoDecision, Outcome::Choice),
                _ => Outcome::NoDecision,
            },
            ("plan" | "permission", ("pending", _)) => Outcome::Pending,
            ("plan" | "permission", ("resolved", Some("allow"))) => Outcome::Allow,
            ("plan" | "permission", ("resolved", Some("deny"))) => Outcome::Deny,
            _ => Outcome::NoDecision,
        }
    }
}

impl Cards for Permission {
    fn permission_requested(&self, id: &TaskId, session: &str, tool: &str, detail: &str) -> Option<Opened> {
        self.open(id, session, tool, detail)
    }

    fn question_requested(
        &self,
        id: &TaskId,
        session: &str,
        question: &str,
        options: &[(String, String)],
    ) -> Option<Opened> {
        self.open_question(id, session, question, options)
    }

    fn plan_requested(&self, id: &TaskId, session: &str, path: &str, plan: &str) -> Option<Opened> {
        self.open_plan(id, session, path, plan)
    }

    fn plan_at_terminal(&self, id: &TaskId, session: &str) {
        self.note_plan(id, session);
    }

    fn question_at_terminal(&self, id: &TaskId, session: &str, question: &str) {
        self.note_question(id, session, question);
    }

    fn permission_at_terminal(&self, id: &TaskId, session: &str, tool: &str, detail: &str) {
        self.terminal(id, session, tool, detail);
    }

    fn presence_window_s(&self) -> i64 {
        if self.cfg.enabled { self.cfg.presence_window_s } else { 0 }
    }

    fn pending_card(&self, id: i64) -> Option<(TaskId, String, i64)> {
        let (task, session, created) = self.store.pending_of(self.side.name(), id).ok().flatten()?;
        Some((TaskId::parse(&task).ok()?, session, created))
    }

    fn hand_over(&self, id: i64, now_ms: i64) -> bool {
        self.store.hand_over(id, now_ms).unwrap_or(false)
    }

    fn interaction_outcome(&self, id: i64) -> Outcome {
        self.outcome(id)
    }
}
