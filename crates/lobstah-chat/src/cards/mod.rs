//! The permission, question, plan, run-menu, reopen and recover card flows and the card end, written against the delivery contract.
//!
//! The seams are small. The adapter side supplies each one:
//! - `Side`: the channel name, the log label, how an action becomes an id, the stored button form, the place of an ended card.
//! - `Wire`: the replies of one tap: answer it, clear the buttons, say a line, move the turn on.
//! - `Env`: the clock, the log and the wake of the send thread.
//! - `CardStore`: the store calls, so a test store can reject what the real store rejects.
//!
//! The contract `Channel` clears the buttons of an ended card. A permission card offers `Allow once` and `Deny` only, a plan card its two choices, a question card one button per stored option.
//! Every failure ends in no decision. A log line holds ids and fixed words, never card text.

mod end;
mod json;
mod menu;
mod menu_store;
mod multi;
mod permission;
mod plan;
mod question;
mod recover;
mod reopen;
mod run;
mod store;
mod tap;

#[cfg(test)]
mod tests;

use lobstah_core::channel::button::Action;
use lobstah_core::channel::ids::{ActionId, AreaId, ChannelName, ThreadId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_tasks::{InteractionRow, Log, Target};

pub use end::{CLOSED_LINE, CardEnd, EXPIRED_LINE, HANDOVER_LINE, end_line};
pub use json::{commands_json, commands_of};
pub use menu::{ANSWER_HANDLED, ANSWER_NOT_RUN, Desk, Menu};
pub use menu_store::MenuStore;
pub use multi::Multi;
pub use permission::{Config, Permission, keyboard};
pub use plan::{decide_plan, keyboard as plan_keyboard};
pub use question::{ANSWERED, decide_question, keyboard as question_keyboard, options_json};
pub use recover::{
    ANSWER_DONE, ANSWER_FAILED, ANSWER_LEFT, ANSWER_RECOVERING, ANSWER_STALE, CARD_TEXT, DONE_INDEX, DONE_LABEL,
    LEAVE_INDEX, LEAVE_LABEL, LINE_FAILED, LINE_LEFT, LINE_RECOVERING, LINE_RUNNING, LINE_STALE, LIST_MAX, MarkDone,
    NONE_LINE, NOT_NEEDED, Offer, RECOVER_INDEX, RECOVER_LABEL, RECOVER_PAYLOAD, RecoverList, RecoverOffered,
    list_lines, list_text, offer, recover_keyboard, recover_list, recover_reply,
};
pub use reopen::{
    ANSWER_CANCELLED, ANSWER_FULL, ANSWER_NOT_QUEUED, ANSWER_NOT_STARTED, ANSWER_REOPENED, ARCHIVED_LINE, CANCEL_INDEX,
    CANCEL_LABEL, DONE_LINE, REOPEN, REOPEN_FAILED, REOPEN_INDEX, REOPEN_LABEL, reopen_keyboard, reopen_reply,
};
pub use run::{
    ANSWER_RUNNING, MENU_MAX, NO_RECENT, Offered, RUN, RUN_FAILED, RUN_NOT_LIVE, RUN_NOT_OPEN, RUN_STALE, RUN_WAITING,
    RUN_WORKING, TAP_LINE, run_keyboard, run_refusal,
};
pub use store::CardStore;
pub use tap::{Tap, Wire, decide, route};

/// The expiry of a permission card: ten minutes. SPEC 26 names no value, so this is a fixed choice.
pub const EXPIRY_DEFAULT_MS: i64 = 600_000;
/// Extra time the hook waits after the expiry, so it sees the expired state.
pub const HOOK_SLACK_MS: u64 = 15_000;
/// The index of the `Allow once` button.
pub const ALLOW_INDEX: u32 = 1;
/// The index of the `Deny` button.
pub const DENY_INDEX: u32 = 0;
/// The label of the `Allow once` button.
pub const ALLOW_LABEL: &str = "Allow once";
/// The label of the `Deny` button.
pub const DENY_LABEL: &str = "Deny";

/// The expiry in milliseconds. The override applies only to a test base and only for a positive number.
#[must_use]
pub fn expiry_ms(value: Option<&str>, test_base: bool) -> i64 {
    let given = value.and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0);
    given.filter(|_| test_base).unwrap_or(EXPIRY_DEFAULT_MS)
}

/// The per-channel values and rules of the card flows.
pub trait Side: Send + Sync {
    /// The channel that shows the cards. Every store read and write names it.
    fn name(&self) -> &ChannelName;
    /// The word that starts each log line of this channel.
    fn label(&self) -> &str;
    /// The area and thread to store for a card at this surface. `None` when the channel cannot place a card there.
    fn place(&self, at: &SurfaceRef) -> Option<(Option<AreaId>, Option<ThreadId>)>;
    /// The id of one button. `None` when the channel cannot make it.
    fn action(&self, action: Action, card_id: u64, index: u32) -> Option<ActionId>;
    /// The action, card id and index of a button id. `None` for any id this channel did not make.
    fn read(&self, id: &ActionId) -> Option<(Action, u64, u32)>;
    /// The stored form of the buttons: a label and an id each, in order.
    fn keyboard(&self, buttons: &[(&str, &ActionId)]) -> String;
    /// The message of an ended card and the place for its end line. `None` when the stored ids are unusable.
    fn ended(&self, row: &InteractionRow) -> Option<(MessageRef, Target)>;
}

/// The clock, the log and the wake of the send thread.
pub struct Env {
    pub now_ms: fn() -> i64,
    pub log: Log,
    pub wake: Box<dyn Fn() + Send + Sync>,
}
