//! The question card (SPEC 26): one button per option of a single choice question, the note, and the tap.
//!
//! The switch and the presence rule are the ones of permission cards. The label of an option never goes back to the
//! channel after a tap and never to a log.

use lobstah_core::channel::button::{self, Action};
use lobstah_core::channel::permission::ANSWERED_LINE;
use lobstah_core::channel::question::{answered_line, card_text, note_text};
use lobstah_core::channel::surface::MessageRef;
use lobstah_core::ids::TaskId;
use lobstah_tasks::{InteractionRow, Opened};

use super::tap::{Wire, here};
use super::{Permission, Side};

/// The answer to a tap that won.
pub const ANSWERED: &str = "Answered.";

/// One button per option, in order. The id holds no text. The label is redacted, then cut.
/// Empty when the channel cannot make an id.
#[must_use]
pub fn keyboard(side: &dyn Side, id: i64, options: &[(String, String)]) -> String {
    let card = u64::try_from(id).unwrap_or(0);
    let ids: Option<Vec<_>> =
        (0_u32..).zip(options).map(|(index, _)| side.action(Action::Question, card, index)).collect();
    let Some(ids) = ids else { return String::new() };
    let labels: Vec<String> = options.iter().map(|(label, _)| button::label(label)).collect();
    let buttons: Vec<_> = labels.iter().map(String::as_str).zip(&ids).collect();
    side.keyboard(&buttons)
}

/// A JSON string literal, escaped as `serde_json` escapes it.
pub(super) fn quote(text: &str) -> String {
    let body: String = text
        .chars()
        .map(|c| match c {
            '"' => "\\\"".to_owned(),
            '\\' => "\\\\".to_owned(),
            '\n' => "\\n".to_owned(),
            '\r' => "\\r".to_owned(),
            '\t' => "\\t".to_owned(),
            '\u{8}' => "\\b".to_owned(),
            '\u{c}' => "\\f".to_owned(),
            c if c < ' ' => format!("\\u{:04x}", u32::from(c)),
            c => c.to_string(),
        })
        .collect();
    format!("\"{body}\"")
}

/// The options as the JSON the store keeps: a list of `{"description": .., "label": ..}`. It stays local.
#[must_use]
pub fn options_json(options: &[(String, String)]) -> String {
    let items: Vec<String> = options
        .iter()
        .map(|(label, description)| format!("{{\"description\":{},\"label\":{}}}", quote(description), quote(label)))
        .collect();
    format!("[{}]", items.join(","))
}

/// The option index a tap asks for, or `None` when nothing changes. It reads no store.
/// The row must be a pending question, not past its expiry, on the card message of the tap, with `count` stored
/// options and an index below `count`.
#[must_use]
pub fn decide_question(
    card_id: u64,
    index: u32,
    row: Option<&InteractionRow>,
    count: i64,
    on: Option<&MessageRef>,
    now: i64,
) -> Option<u32> {
    let row = row?;
    let ok = row.kind == "question"
        && row.state == "pending"
        && now < row.expires_at
        && Some(row.id) == i64::try_from(card_id).ok()
        && here(row, on);
    (ok && i64::from(index) < count).then_some(index)
}

impl Permission {
    /// Opens the interaction and queues its card in one write. `None` when the switch is off, the task has no place
    /// or a write fails.
    pub(super) fn open_question(
        &self,
        id: &TaskId,
        session: &str,
        question: &str,
        options: &[(String, String)],
    ) -> Option<Opened> {
        if !self.cfg.enabled {
            return None;
        }
        let payload = options_json(options);
        let made = self.with_new(id, session, self.cfg.expiry_ms, |new| {
            let text = card_text(question, options);
            self.store.open_question(new, &payload, &text, Box::new(|n| keyboard(&*self.side, n, options)))
        })?;
        let Ok(interaction) = made else {
            self.note(&format!("a question card could not be queued for task {id}"));
            return None;
        };
        (self.env.wake)();
        Some(Opened { id: interaction, wait_ms: self.wait_ms() })
    }

    /// Records a question that Claude draws in the terminal and queues one note, with no buttons.
    pub(super) fn note_question(&self, id: &TaskId, session: &str, question: &str) {
        if !self.cfg.enabled {
            return;
        }
        let Some(made) = self.with_new(id, session, 0, |new| self.store.note_question(new, &note_text(question)))
        else {
            return;
        };
        if made.is_ok() {
            (self.env.wake)();
        } else {
            self.note(&format!("a question note could not be queued for task {id}"));
        }
    }

    pub(super) fn question_tap(
        &self,
        wire: &dyn Wire,
        (card, index): (u64, u32),
        row: Option<InteractionRow>,
        on: Option<&MessageRef>,
    ) {
        let id = i64::try_from(card).unwrap_or(0);
        let count = self.store.option_count(id).ok().flatten().unwrap_or(0);
        let Some(index) = decide_question(card, index, row.as_ref(), count, on, (self.env.now_ms)()) else {
            return wire.answer(ANSWERED_LINE);
        };
        match self.store.resolve_choice(id, i64::from(index), self.side.name().as_str(), (self.env.now_ms)()) {
            Ok(true) => {}
            Ok(false) => return wire.answer(ANSWERED_LINE),
            Err(_) => {
                self.note("the question resolve failed");
                return wire.answer(ANSWERED_LINE);
            }
        }
        wire.clear();
        wire.answer(ANSWERED);
        if let Some(row) = row {
            wire.say(&row, &answered_line(index));
            if !wire.question_answered(&row.task_id) {
                self.note("the turn did not leave QUESTION");
            }
        }
    }
}
