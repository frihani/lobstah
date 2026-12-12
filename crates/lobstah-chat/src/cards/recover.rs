//! The recover list and the recover card (SPEC 28, 33): a list of interrupted tasks and a card with three buttons.
//!
//! The card is stored with kind `run` and payload `recover-card`. A tap is checked with no write, taken atomically,
//! its buttons cleared, and only then acted on. The unlocked recovery read is a fast path only. Mark Done runs the
//! use case that needs an open task with interrupted work. Recover runs the `recover` use case with the task id
//! only: the tap never names a session, and the use case never replaces a starting or live runtime. The `Desk` has
//! no kill call. The card never appears on its own, and no button deletes or purges anything.

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::button::Action;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_core::state::Recovery;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, CardRow, Recovered};

use super::menu::{ANSWER_HANDLED, Desk, Menu, shown_at};
use super::run::RUN;
use super::{Side, Wire};

pub const NONE_LINE: &str = "Nothing needs recovery.";
pub const NOT_NEEDED: &str = "This task does not need recovery.";
pub const CARD_TEXT: &str = "This task was interrupted while Claude was working.";
pub const RECOVER_LABEL: &str = "Recover & Continue";
pub const LEAVE_LABEL: &str = "Leave Paused";
pub const DONE_LABEL: &str = "Mark Done";
pub const ANSWER_RECOVERING: &str = "Recovering.";
pub const ANSWER_LEFT: &str = "Left paused.";
pub const ANSWER_DONE: &str = "Done.";
pub const ANSWER_STALE: &str = "This task no longer needs recovery.";
pub const ANSWER_FAILED: &str = "Could not recover.";
pub const LINE_RECOVERING: &str = "Recovering. Claude resumes the same session.";
pub const LINE_LEFT: &str = "Left paused. Nothing changed. Run /recover to review it again.";
pub const LINE_STALE: &str = "This task no longer needs recovery. Nothing changed.";
pub const LINE_RUNNING: &str = "Claude already runs for this task. Nothing changed.";
pub const LINE_FAILED: &str = "Lobstah could not recover this task. Nothing changed.";

/// The payload that tells a recover card from a run card, which stores its commands there. The kind is `run`.
pub const RECOVER_PAYLOAD: &str = "recover-card";
/// The button index of `Recover & Continue`.
pub const RECOVER_INDEX: u32 = 0;
/// The button index of `Leave Paused`.
pub const LEAVE_INDEX: u32 = 1;
/// The button index of `Mark Done`.
pub const DONE_INDEX: u32 = 2;
/// Most tasks one list names.
pub const LIST_MAX: usize = 20;

/// What the use case that marks an interrupted task done came to. The tool says which line fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkDone {
    /// The task is done. The line says whether this tap changed it.
    Done(&'static str),
    /// The task no longer waits for a recovery decision.
    NotNeeded,
    /// The use case failed. The line says why.
    Failed(&'static str),
}

/// What an offer of the recover card came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoverOffered {
    /// The card is made and queued.
    Queued,
    /// The task needs no recovery. The caller says `NOT_NEEDED`.
    NotNeeded,
    /// Nothing was offered. The caller says its failure line.
    Failed,
}

/// What the recover list holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoverList {
    /// The list could not be read. The caller says its failure line.
    Failed,
    /// No task needs recovery. The caller says `NONE_LINE`.
    Empty,
    /// The redacted text of the list.
    Text(Outgoing),
}

/// What `/recover` does for one task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    Card,
    Plain,
}

/// A card only for an open task that was cut off while Claude worked. Every other state gets the plain line.
#[must_use]
pub const fn offer(lifecycle: Lifecycle, recovery: Recovery) -> Offer {
    match (lifecycle, recovery) {
        (Lifecycle::Open, Recovery::InterruptedWork) => Offer::Card,
        _ => Offer::Plain,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Recover,
    Leave,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecoverDecision {
    /// Nothing changes. The tap is answered "Already handled".
    Handled,
    /// Take this card and act on the choice.
    Take { card_id: i64, choice: Choice },
}

/// The three buttons of a recover card, in order. Empty when the channel cannot make an id.
#[must_use]
pub fn recover_keyboard(side: &dyn Side, id: i64) -> String {
    let card = u64::try_from(id).unwrap_or(0);
    let made: Option<Vec<_>> = [(RECOVER_LABEL, RECOVER_INDEX), (LEAVE_LABEL, LEAVE_INDEX), (DONE_LABEL, DONE_INDEX)]
        .into_iter()
        .map(|(text, index)| side.action(Action::Recover, card, index).map(|a| (text, a)))
        .collect();
    match made {
        Some(made) => {
            let pairs: Vec<_> = made.iter().map(|(text, id)| (*text, id)).collect();
            side.keyboard(&pairs)
        }
        None => String::new(),
    }
}

/// The decision for one tap on a card as stored. It reads no store.
pub(super) fn decide_recover(
    card_id: i64,
    index: u32,
    card: Option<&CardRow>,
    on: Option<&MessageRef>,
) -> RecoverDecision {
    let Some(card) = card else { return RecoverDecision::Handled };
    let here = card.id == card_id
        && card.kind == RUN
        && card.payload == RECOVER_PAYLOAD
        && card.state == "open"
        && shown_at(card, on);
    let choice = match (here, index) {
        (true, RECOVER_INDEX) => Choice::Recover,
        (true, LEAVE_INDEX) => Choice::Leave,
        (true, DONE_INDEX) => Choice::Done,
        _ => return RecoverDecision::Handled,
    };
    RecoverDecision::Take { card_id, choice }
}

/// The toast and the line in the card place for the result of a recover. It reads no store.
#[must_use]
pub fn recover_reply(done: &Result<Recovered, AppError>) -> (&'static str, &'static str) {
    match done {
        Ok(Recovered::Session(a)) if a.resumed => (ANSWER_RECOVERING, LINE_RECOVERING),
        Ok(Recovered::Session(_)) => (ANSWER_STALE, LINE_RUNNING),
        Ok(_) => (ANSWER_FAILED, LINE_FAILED),
        Err(AppError::TaskDone) => (ANSWER_STALE, LINE_STALE),
        Err(_) => (ANSWER_FAILED, LINE_FAILED),
    }
}

/// One redacted line per task, at most `LIST_MAX`. A task is its short id and its shaped title.
#[must_use]
pub fn list_lines(tasks: &[(String, String)]) -> Vec<Outgoing> {
    tasks.iter().take(LIST_MAX).map(|(id, title)| Outgoing::new(&format!("{id}  {title}"))).collect()
}

/// The text of the list: a count, one line per task, the cap line and the footer of the channel. Each line is redacted alone.
#[must_use]
pub fn list_text(lines: &[Outgoing], total: usize, foot: &str) -> Outgoing {
    let head = Outgoing::new(&format!("{total} task(s) need recovery:"));
    let mut all = vec![head]; // no-mut: the parts are pushed below
    all.extend(lines.iter().cloned());
    if total > lines.len() {
        all.push(Outgoing::new(&format!("and {} more", total.saturating_sub(lines.len()))));
    }
    all.push(Outgoing::new(foot));
    Outgoing::lines(&all)
}

/// The recover list: every task that needs recovery, read through the desk, with the footer of the channel.
#[must_use]
pub fn recover_list(desk: &dyn Desk, foot: &str) -> RecoverList {
    match desk.interrupted() {
        Err(_) => RecoverList::Failed,
        Ok(tasks) if tasks.is_empty() => RecoverList::Empty,
        Ok(tasks) => RecoverList::Text(list_text(&list_lines(&tasks), tasks.len(), foot)),
    }
}

impl Menu {
    /// Offers the recover card of the task at the place. The card is made only for an open interrupted task.
    pub fn offer_recover(&self, desk: &dyn Desk, at: &SurfaceRef, selector: &str) -> RecoverOffered {
        let Ok((task_id, lifecycle, recovery)) = desk.recovery(selector) else { return RecoverOffered::Failed };
        if offer(lifecycle, recovery) == Offer::Plain {
            return RecoverOffered::NotNeeded;
        }
        let Ok(card_id) = self.make(&task_id, RUN, at, RECOVER_PAYLOAD) else { return RecoverOffered::Failed };
        let keyboard = recover_keyboard(&*self.side, card_id);
        if keyboard.is_empty() {
            return RecoverOffered::Failed;
        }
        self.queue(desk, at, CARD_TEXT, &keyboard, card_id);
        RecoverOffered::Queued
    }

    /// A tap on a recover card. A tap on a card of another kind, state or place does nothing.
    pub(super) fn recover_tap(
        &self,
        wire: &dyn Wire,
        desk: &dyn Desk,
        (id, index): (i64, u32),
        card: Option<&CardRow>,
        on: Option<&MessageRef>,
    ) {
        let (RecoverDecision::Take { card_id, choice }, Some(on)) = (decide_recover(id, index, card, on), on) else {
            return wire.answer(ANSWER_HANDLED);
        };
        let row = match self.store.take(card_id, &self.at(on)) {
            Ok(Some(row)) => row,
            Ok(None) => return wire.answer(ANSWER_HANDLED),
            Err(_) => {
                self.note(desk, "the card take failed");
                return wire.answer(ANSWER_FAILED);
            }
        };
        wire.clear();
        if choice == Choice::Leave {
            wire.answer(ANSWER_LEFT);
            return wire.say_card(&row, LINE_LEFT);
        }
        let needed =
            desk.recovery(&row.task_id).is_ok_and(|(_, lifecycle, recovery)| offer(lifecycle, recovery) == Offer::Card);
        if !needed {
            wire.answer(ANSWER_STALE);
            return wire.say_card(&row, LINE_STALE);
        }
        if choice == Choice::Recover {
            let (answer, line) = recover_reply(&desk.recover(&row.task_id));
            wire.answer(answer);
            return wire.say_card(&row, line);
        }
        match desk.mark_done(&row.task_id) {
            MarkDone::Done(line) => {
                wire.answer(ANSWER_DONE);
                wire.say_card(&row, line);
            }
            MarkDone::NotNeeded => {
                wire.answer(ANSWER_STALE);
                wire.say_card(&row, LINE_STALE);
            }
            MarkDone::Failed(line) => {
                wire.answer(ANSWER_FAILED);
                wire.say_card(&row, line);
            }
        }
    }
}
