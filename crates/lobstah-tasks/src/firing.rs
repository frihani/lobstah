//! Reminder firing (SPEC 68.8, 68.10) and the `stop_when_idle` flag (SPEC 68.9 rules 1 and 2). Only `fire_due` calls it.
//!
//! Lock order: the one `changing` lock, taken per reminder, then the store's own lock.
//! The reminder is re-read under the lock first. A cancelled or fired one is skipped before any write.
//! Write order, because delivery is at most once (see `deliver.rs`): reopen if done, then the conditional fired mark,
//! then the queue write, then the paste or the resume. A daemon stop after the mark and before the queue write loses
//! the prompt. It never delivers twice, because a fired reminder never fires again. This is the opposite of the
//! spec text "queue first, then mark", which would deliver twice if the daemon stopped between the two writes.
//! The queue has room (checked under the lock) before the mark, so a full queue leaves the reminder pending.
//! A resume is ready at the own-session `SessionStart` hook: `after_start` pastes a queued reminder then, and no timer runs.
//! No reminder text reaches a log or an error.

use crate::delayed::Kind;
use crate::errors::AppError;
use crate::ports::{Force, TaskRecord};
use crate::reminders::{ReminderError, ReminderItem, ReminderRow};
use crate::tasks::Tasks;
use crate::turns::TURN_TEXT_MAX;
use lobstah_core::ids::ReminderId;
use lobstah_core::input::{self, QUEUE_MAX, Route};
use lobstah_core::recover::recovery_after_hook;
use lobstah_core::state::{Recovery, Runtime, States, Turn};
use lobstah_core::task::{Action, Lifecycle};
use lobstah_core::telegram::nudge;
use lobstah_core::{recur, reminder, search};

/// Most reminders one `fire_due` call handles. A broken series cannot loop inside one call.
pub const FIRE_BATCH_MAX: usize = 200;

/// What `fire_due` found. Each list holds reminder items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FireReport {
    /// Delivered, queued, queued behind a resume, or reopened a done task. In a dry run: what would happen.
    pub fired: Vec<ReminderItem>,
    /// Due, but the task needs recovery confirmation. Left pending.
    pub needs_recover: Vec<ReminderItem>,
    /// Due, but the last turn of the task failed. Left pending.
    pub turn_failed: Vec<ReminderItem>,
}

enum Outcome {
    Fired(&'static str),
    Recover,
    Failed,
}

impl Tasks {
    /// Fires the pending reminders that are due at `now`, oldest first, at most [`FIRE_BATCH_MAX`]. See SPEC 68.8.
    /// With `dry_run` it classifies and writes nothing. One failing reminder is logged and skipped.
    ///
    /// # Errors
    ///
    /// Fails when the due list cannot be read.
    pub fn fire_due(&self, now: &str, dry_run: bool) -> Result<FireReport, ReminderError> {
        let due = self.store.due_reminders(now, FIRE_BATCH_MAX)?;
        let mut report = FireReport::default(); // no-mut: filled in the loop
        for row in due {
            let found = self.guard().and_then(|_changing| self.fire_one(&row, now, dry_run));
            let (outcome, task) = match found {
                Ok(Some(found)) => found,
                Ok(None) => continue,
                Err(_) => {
                    self.fire_log(&row, "failed, left alone");
                    continue;
                }
            };
            let mut shown = row; // no-mut: the fired fields are set below
            let list = match outcome {
                Outcome::Fired(via) => {
                    now.clone_into(&mut shown.fired_at);
                    via.clone_into(&mut shown.fired_via);
                    &mut report.fired
                }
                Outcome::Recover => &mut report.needs_recover,
                Outcome::Failed => &mut report.turn_failed,
            };
            list.push(ReminderItem {
                row: shown,
                task_title: task.title.clone(),
                task_short_id: task.short_id.to_string(),
            });
        }
        Ok(report)
    }

    /// One reminder, under the lock. `None` means skipped: the reminder is no longer pending or the mark lost a race.
    fn fire_one(&self, row: &ReminderRow, now: &str, dry_run: bool) -> Result<Option<(Outcome, TaskRecord)>, AppError> {
        let Some(fresh) = self.still_pending(row)? else {
            return Ok(None);
        };
        let row = &fresh;
        let task = self.get_task(row.task_id.as_str())?;
        let route = input::route(task.lifecycle, task.recovery, task.turn, task.runtime);
        let via = match route {
            Route::NeedsRecovery => {
                if !dry_run {
                    self.nudge(row, &task, &nudge::recovery_reason(&task.title, &task.short_id.to_string()));
                }
                return Ok(Some((Outcome::Recover, task)));
            }
            Route::QueueWithError => {
                if !dry_run {
                    self.nudge(row, &task, &nudge::failed_reason(&task.title, &task.short_id.to_string()));
                }
                return Ok(Some((Outcome::Failed, task)));
            }
            Route::Inject => "inject",
            Route::Queue => "queue",
            Route::ResumeThenInject | Route::NeedsReopen => "resume_then_inject",
        };
        if dry_run {
            return Ok(Some((Outcome::Fired(via), task)));
        }
        if !input::text_ok(&row.prompt, TURN_TEXT_MAX) {
            return Err(AppError::InvalidInput("the reminder text cannot be delivered"));
        }
        if self.store.pending_inputs(&task.id)? >= QUEUE_MAX {
            return Err(AppError::InvalidInput("the task already has 100 pending inputs"));
        }
        if route == Route::NeedsReopen {
            self.apply_locked(task.id.as_str(), Action::Reopen, Force::No)?;
        }
        if !self.store.mark_fired(&row.id, via, now)? {
            return Ok(None);
        }
        match route {
            Route::Inject | Route::Queue => self.deliver_now(row, &task),
            _ => self.queue_and_resume(row, &task, now),
        }
        self.after_fired(row, &task, now);
        Ok(Some((Outcome::Fired(via), task)))
    }

    /// The one-time nudge (SPEC 68.8). Once the notifier queued it, the adapter sets `stuck_notified_at`.
    /// A row that has the mark sends nothing. The notifier sends nothing for a task with no topic, so the next run retries.
    fn nudge(&self, row: &ReminderRow, task: &TaskRecord, reason: &str) {
        if row.stuck_notified_at.is_empty() {
            self.notifier.reminder_stuck(&task.id, &row.id, &nudge::nudge_text(&row.prompt, reason));
        }
    }

    /// Re-reads the reminder under the lock. Some only if it is pending and still belongs to the same task.
    fn still_pending(&self, row: &ReminderRow) -> Result<Option<ReminderRow>, AppError> {
        let found = self.store.find_reminders(&row.id)?;
        Ok(found
            .into_iter()
            .find(|r| r.id == row.id && r.task_id == row.task_id && r.fired_at.is_empty() && r.cancelled_at.is_empty()))
    }

    /// Routes 4 and 6: the shared send path queues the prompt and pastes it when the session is idle.
    fn deliver_now(&self, row: &ReminderRow, task: &TaskRecord) {
        if self.send_locked(task.id.as_str(), &row.prompt, "reminder").is_err() {
            self.fire_log(row, "delivery failed after the mark, the prompt may be lost");
        }
    }

    /// Routes 5 and 1: queues the prompt and resumes the session. The paste waits for `SessionStart`.
    fn queue_and_resume(&self, row: &ReminderRow, task: &TaskRecord, now: &str) {
        if !matches!(self.store.queue_input(&task.id, &row.prompt, "reminder", now, QUEUE_MAX), Ok(Some(_))) {
            return self.fire_log(row, "queue write failed after the mark, the prompt is lost");
        }
        if self.attach_locked(task.id.as_str(), false).is_err() {
            self.fire_log(row, "resume failed, the prompt stays queued and is not retried");
        }
    }

    /// Stamps the activity time, sets the idle-stop flag, then arms the next occurrence of a repeating reminder.
    /// The stamp comes first, so the flag never exists with an activity time older than the firing.
    /// A failed stamp leaves the flag off.
    fn after_fired(&self, row: &ReminderRow, task: &TaskRecord, now: &str) {
        let stamped = row.keep_open || self.store.touch_activity(&task.id, &self.clock.now()).is_ok();
        if !stamped {
            self.fire_log(row, "activity stamp failed, stop flag left off");
        }
        if self.store.set_stop_when_idle(&task.id, stamped && !row.keep_open).is_err() {
            self.fire_log(row, "stop flag write failed");
        }
        if !row.recur.is_empty() && self.next_occurrence(row, now).is_err() {
            self.fire_log(row, "next occurrence failed, the series ended");
        }
    }

    /// The next pending reminder: same task, prompt, rule and flag, due after the fired one's own `due_at`.
    fn next_occurrence(&self, row: &ReminderRow, now: &str) -> Result<(), AppError> {
        let bad = AppError::InvalidInput("the stored rule or time is not valid");
        let rule = recur::parse(&row.recur).map_err(|_| bad.clone())?;
        let due = search::epoch_secs(&row.due_at).ok_or(bad)?;
        self.store.insert_reminder(&ReminderRow {
            id: ReminderId::from_bytes(self.ids.uuid_bytes()).to_string(),
            created_at: now.to_owned(),
            due_at: search::rfc3339(recur::next_after(&rule, due)),
            fired_at: String::new(),
            fired_via: String::new(),
            cancelled_at: String::new(),
            stuck_notified_at: String::new(),
            ..row.clone()
        })
    }

    /// On `UserPromptSubmit`: a prompt that is not a reminder means a person works in the session (SPEC 68.9 rule 2).
    pub(crate) fn clear_idle_flag(&self, task: &TaskRecord, source: Option<&str>) {
        if source != Some("reminder") && self.store.stop_when_idle(&task.id) == Ok(true) {
            self.store.set_stop_when_idle(&task.id, false).ok();
        }
    }

    /// On the own-session `SessionStart`: schedules the paste of the head if it is a reminder or a Telegram prompt.
    /// A Telegram row never sets `stop_when_idle`: the first prompt is a normal prompt, and `clear_idle_flag` clears the flag when it submits.
    /// The paste runs after the hook reply (see `delayed`).
    /// A resume never resends the first prompt (DECISIONS 25), so the queue holds the only prompt to send.
    pub(crate) fn after_start(&self, task: &TaskRecord, before: States, next: States) -> States {
        let clean =
            task.lifecycle == Lifecycle::Open && recovery_after_hook(task.recovery, next.runtime) == Recovery::None;
        let ready = before.runtime == Runtime::Starting && next.runtime == Runtime::Live;
        if !ready || !clean || !matches!(next.turn, Turn::New | Turn::Waiting) {
            return next;
        }
        match self.store.next_input(&task.id) {
            Ok(Some(head)) if crate::delayed::starts_with(&head.source) => {}
            _ => return next,
        }
        self.schedule(task, Kind::Start);
        next
    }

    fn fire_log(&self, row: &ReminderRow, what: &str) {
        if let Some(log) = self.folders.as_ref().and_then(|p| p.log.as_ref()) {
            log(&format!("lobstah: reminder {}: {what}", reminder::short_id(&row.id)));
        }
    }
}
