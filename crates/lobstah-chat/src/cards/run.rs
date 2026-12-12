//! The run menu card: up to three recent commands of a task as buttons, and the tap that runs one.
//!
//! The command is read from the stored payload at tap time, never from the tap. A tap takes the card (open to used),
//! clears the buttons, then runs, so a second tap cannot run the command twice.

use lobstah_core::channel::button::{Action, label};
use lobstah_core::channel::ids::ActionId;
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{AppError, CardRow};

use super::json::{commands_json, commands_of};
use super::menu::{ANSWER_HANDLED, ANSWER_NOT_RUN, Desk, Menu, shown_at};
use super::{Side, Wire};

pub const NO_RECENT: &str = "No recent command to run.";
pub const TAP_LINE: &str = "Tap a command to run it.";
pub const ANSWER_RUNNING: &str = "Running.";
pub const RUN_WORKING: &str = "Claude is working. Send /esc first. Nothing was run.";
pub const RUN_WAITING: &str = "Claude waits for an answer in the terminal. Nothing was run.";
pub const RUN_NOT_LIVE: &str = "Claude is not running for this task. Nothing was run.";
pub const RUN_STALE: &str = "That command is no longer offered. Nothing was run.";
pub const RUN_NOT_OPEN: &str = "This task is not open. Nothing was run.";
pub const RUN_FAILED: &str = "Lobstah could not run that. Nothing was run.";

/// The kind name of a run card.
pub const RUN: &str = "run";
/// Most commands one run card offers.
pub const MENU_MAX: usize = 3;

/// What an offer of the run menu came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offered {
    /// The card is made and queued.
    Queued,
    /// The task holds no recent command. The caller says `NO_RECENT`.
    NoRecent,
    /// Nothing was offered. The caller says its failure line.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunDecision {
    /// Nothing changes. The tap is answered "Already handled".
    Handled,
    /// Take this card and run the command at this index.
    Run { card_id: i64, index: usize },
}

/// The run buttons: one per command, labelled with the redacted command. Empty when the channel cannot make an id.
#[must_use]
pub fn run_keyboard(side: &dyn Side, id: i64, commands: &[String]) -> String {
    let card = u64::try_from(id).unwrap_or(0);
    let ids: Option<Vec<ActionId>> = (0_u32..).zip(commands).map(|(i, _)| side.action(Action::Run, card, i)).collect();
    let labels: Vec<String> = commands.iter().map(|c| label(c)).collect();
    match ids {
        Some(ids) => {
            let pairs: Vec<(&str, &ActionId)> = labels.iter().map(String::as_str).zip(&ids).collect();
            side.keyboard(&pairs)
        }
        None => String::new(),
    }
}

/// The decision for one tap on a card as stored. It reads no store.
pub(super) fn decide_run(card_id: i64, index: u32, card: Option<&CardRow>, on: Option<&MessageRef>) -> RunDecision {
    let Some(card) = card else { return RunDecision::Handled };
    let here = card.id == card_id && card.kind == RUN && card.state == "open" && shown_at(card, on);
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    if here && index < commands_of(&card.payload).len() {
        RunDecision::Run { card_id, index }
    } else {
        RunDecision::Handled
    }
}

/// The line for a refused run. The use case error text never holds the command.
#[must_use]
pub fn run_refusal(e: &AppError) -> &'static str {
    match e {
        AppError::TaskDone => RUN_NOT_OPEN,
        AppError::InvalidInput(m) if m.contains("working") => RUN_WORKING,
        AppError::InvalidInput(m) if m.contains("waits for an answer") => RUN_WAITING,
        AppError::InvalidInput(m) if m.contains("no live") => RUN_NOT_LIVE,
        AppError::InvalidInput(m) if m.contains("no longer offered") => RUN_STALE,
        _ => RUN_FAILED,
    }
}

impl Menu {
    /// Offers the recent commands of the task as one run card at the place. A newer card cancels the older one.
    pub fn offer(&self, desk: &dyn Desk, at: &SurfaceRef, task_id: &str) -> Offered {
        let Ok(commands) = desk.recent_commands(task_id, MENU_MAX) else { return Offered::Failed };
        if commands.is_empty() {
            return Offered::NoRecent;
        }
        let Ok(card_id) = self.replace(desk, (task_id, RUN), at, &commands_json(&commands)) else {
            return Offered::Failed;
        };
        let keyboard = run_keyboard(&*self.side, card_id, &commands);
        if keyboard.is_empty() {
            return Offered::Failed;
        }
        self.queue(desk, at, TAP_LINE, &keyboard, card_id);
        Offered::Queued
    }

    pub(super) fn run_tap(
        &self,
        wire: &dyn Wire,
        desk: &dyn Desk,
        (id, index): (i64, u32),
        card: Option<&CardRow>,
        on: Option<&MessageRef>,
    ) {
        let (RunDecision::Run { card_id, index }, Some(on)) = (decide_run(id, index, card, on), on) else {
            return wire.answer(ANSWER_HANDLED);
        };
        let row = match self.store.take(card_id, &self.at(on)) {
            Ok(Some(row)) => row,
            Ok(None) => return wire.answer(ANSWER_HANDLED),
            Err(_) => {
                self.note(desk, "the card take failed");
                return wire.answer(ANSWER_NOT_RUN);
            }
        };
        wire.clear();
        let Some(command) = commands_of(&row.payload).into_iter().nth(index) else {
            return wire.answer(ANSWER_HANDLED);
        };
        match desk.run_command(&row.task_id, &command) {
            Ok(()) => wire.answer(ANSWER_RUNNING),
            Err(e) => {
                wire.answer(ANSWER_NOT_RUN);
                wire.say_card(&row, run_refusal(&e));
            }
        }
    }
}
