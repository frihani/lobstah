//! Delivery of queued input after a hook reply, never inside it.
//!
//! Claude's input box is not ready while its own `SessionStart` or `Stop` hook still runs. A hook handler
//! therefore only schedules a delivery. The daemon takes the schedule after the reply is written, waits
//! the settle time on its own short-lived thread, then calls `deliver_scheduled`. The wait holds no lock.
//!
//! A task has at most one pending delivery. A second schedule for the same task changes the kind and starts nothing.
//! A delivery that never runs claims nothing: the row stays queued for the next `Stop` or session start.
//! A failed paste of a `telegram` head, at start or at `Stop`, tells the user through `Notifier::input_failed`.
//! The requeued row is tried again at the next `send` to the task or the next `Stop`.

use crate::deliver::Delivery;
use crate::ports::TaskRecord;
use crate::tasks::Tasks;
use lobstah_core::ids::TaskId;
use lobstah_core::state::{Recovery, Runtime, Turn};
use lobstah_core::task::Lifecycle;
use std::time::Duration;

/// Wait after `SessionStart`. The Go original waits 750 ms before it drains the queue.
pub const START_SETTLE: Duration = Duration::from_millis(750);

/// Wait after `Stop`. Shorter: Claude has drawn its box and only its own Stop hook still runs.
pub const STOP_SETTLE: Duration = Duration::from_millis(400);

/// Which hook scheduled the delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Start,
    Stop,
}

/// One delivery the daemon must run after `settle`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheduled {
    pub task_id: TaskId,
    pub settle: Duration,
}

/// The pending deliveries and the schedules not yet taken.
#[derive(Default)]
pub(crate) struct Delayed {
    pending: Vec<(TaskId, Kind)>,
    outbox: Vec<Scheduled>,
}

impl Tasks {
    /// Schedules a delivery for the task. Returns false when one is already pending: its kind becomes `kind`.
    pub(crate) fn schedule(&self, task: &TaskRecord, kind: Kind) -> bool {
        let Ok(mut d) = self.delayed.lock() else { return false }; // no-mut: pending and outbox change
        if let Some(entry) = d.pending.iter_mut().find(|(id, _)| *id == task.id) {
            entry.1 = kind;
            return false;
        }
        d.pending.push((task.id.clone(), kind));
        let settle = if kind == Kind::Start { START_SETTLE } else { STOP_SETTLE };
        d.outbox.push(Scheduled { task_id: task.id.clone(), settle });
        true
    }

    /// Cancels the pending delivery of the task, as a typed prompt does.
    pub(crate) fn cancel_delivery(&self, id: &TaskId) {
        // no-mut: pending changes
        if let Ok(mut d) = self.delayed.lock() {
            d.pending.retain(|(t, _)| t != id);
        }
    }

    fn unpend(&self, id: &TaskId) -> Option<Kind> {
        let mut d = self.delayed.lock().ok()?; // no-mut: pending changes
        let at = d.pending.iter().position(|(t, _)| t == id)?;
        Some(d.pending.remove(at).1)
    }

    /// The schedules made since the last call. The daemon runs each after its settle time.
    pub fn take_scheduled(&self) -> Vec<Scheduled> {
        // no-mut: take empties the outbox
        self.delayed.lock().map(|mut d| std::mem::take(&mut d.outbox)).unwrap_or_default()
    }

    /// Delivers the head of the queue if the gate still holds. Takes the `changing` guard; the caller has waited already.
    pub fn deliver_scheduled(&self, scheduled: &Scheduled) {
        let Ok(_changing) = self.guard() else { return };
        let Some(kind) = self.unpend(&scheduled.task_id) else { return };
        let Ok(all) = self.store.list() else { return };
        let Some(task) = all.iter().find(|t| t.id == scheduled.task_id) else { return };
        let live =
            task.lifecycle == Lifecycle::Open && task.runtime == Runtime::Live && task.recovery == Recovery::None;
        let turn_ok = match kind {
            Kind::Start => matches!(task.turn, Turn::New | Turn::Waiting),
            Kind::Stop => task.turn == Turn::Working,
        };
        let head = self.store.next_input(&task.id).ok().flatten();
        let head_ok = match (kind, &head) {
            (Kind::Start, Some(head)) => starts_with(&head.source),
            (Kind::Stop, Some(_)) => true,
            _ => false,
        };
        let outcome = if live && turn_ok && head_ok { Some(self.deliver_head(task)) } else { None };
        let delivered = matches!(outcome, Some(Delivery::Done(_)));
        if head.is_some_and(|h| h.source == "telegram") {
            match outcome {
                Some(Delivery::Failed) => self.notifier.input_failed(&task.id, false),
                Some(Delivery::Lost) => self.notifier.input_failed(&task.id, true),
                _ => {}
            }
        }
        let now = self.clock.now();
        if delivered && kind == Kind::Start {
            self.store.set_states(&task.id, task.runtime, Turn::Working, &now).ok();
        } else if !delivered && kind == Kind::Stop && live && task.turn == Turn::Working {
            self.store.set_states(&task.id, task.runtime, Turn::Waiting, &now).ok();
            self.close_turn_record(task, None, &now);
        }
    }
}

/// The sources whose queued head the settled start delivery pastes. A desktop row keeps waiting.
pub(crate) fn starts_with(source: &str) -> bool {
    matches!(source, "reminder" | "telegram")
}
