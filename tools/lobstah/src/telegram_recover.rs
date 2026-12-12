//! The `/recover` command (SPEC 28, 33): a list in General and a card with three buttons in a task topic.
//!
//! The card is stored with kind `run` and payload `recover-card`. A tap is parsed, checked with no write, taken
//! atomically, its buttons cleared, and only then acted on. The unlocked `still_needed` read is a fast path only.
//! Mark Done runs `complete_if_interrupted`: under one lock it needs an open task with interrupted work and an
//! `INTERRUPTED` runtime. Recover runs the `recover` use case of the CLI, which never replaces a `STARTING` or `LIVE` runtime.
//! The card never appears on its own, and no button deletes or purges anything.
use lobstah_core::channel::Outgoing;
use lobstah_core::channel::button::Action;
use lobstah_core::state::Recovery;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::ChannelSurfaces;
use lobstah_tasks::{AppError, Closed, RecoverAction, Recovered, TaskRecord};
use lobstah_telegram::callback;
use lobstah_telegram::ids;
use lobstah_telegram::{Button, CallbackFacts, keyboard_json};

use crate::telegram_card::Tap;
use crate::telegram_command::{ALREADY_DONE, DONE, FAILED, lifecycle_error, list_title};
use crate::telegram_handler::{GENERAL, Handler, NO_TASK, To};
use crate::telegram_outbox::now_ms;
use crate::telegram_rows::{card_here, card_thread, tapped};
use lobstah_chat::cards::ANSWER_HANDLED;
use lobstah_tasks::{CardRow, ChannelCards};

pub const NONE_LINE: &str = "Nothing needs recovery.";
pub const LIST_FOOT: &str = "Open a task's topic and send /recover to review it.";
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

/// The stored kind of a recover card. The table allows `run` and `reopen` only and no migration is made here.
pub(crate) const RECOVER: &str = "run";
/// The payload that tells a recover card from a run card, which stores its commands there.
pub(crate) const RECOVER_PAYLOAD: &str = "recover-card";
/// Most tasks one list names.
const LIST_MAX: usize = 20;

/// The three buttons of a recover card, by index.
const RECOVER_INDEX: u32 = 0;
const LEAVE_INDEX: u32 = 1;
const DONE_INDEX: u32 = 2;

/// Every fixed line, for the tests.
#[cfg(test)]
pub(crate) const ALL: [&str; 17] = [
    NONE_LINE,
    LIST_FOOT,
    NOT_NEEDED,
    CARD_TEXT,
    RECOVER_LABEL,
    LEAVE_LABEL,
    DONE_LABEL,
    ANSWER_RECOVERING,
    ANSWER_LEFT,
    ANSWER_DONE,
    ANSWER_STALE,
    ANSWER_FAILED,
    LINE_RECOVERING,
    LINE_LEFT,
    LINE_STALE,
    LINE_RUNNING,
    LINE_FAILED,
];

/// What `/recover` does in a task topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    Card,
    Plain,
}

/// A card only for an open task that was cut off while Claude worked. Every other state gets the plain line.
pub(crate) const fn offer(lifecycle: Lifecycle, recovery: Recovery) -> Offer {
    match (lifecycle, recovery) {
        (Lifecycle::Open, Recovery::InterruptedWork) => Offer::Card,
        _ => Offer::Plain,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    Recover,
    Leave,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecoverDecision {
    /// Nothing changes. The tap is answered "Already handled".
    Handled,
    /// Take this card and act on the choice.
    Take { card_id: i64, choice: Choice },
}

/// The three buttons, in order.
pub(crate) fn buttons(card_id: i64) -> Vec<Button> {
    let id = u64::try_from(card_id).unwrap_or(0);
    [(RECOVER_LABEL, RECOVER_INDEX), (LEAVE_LABEL, LEAVE_INDEX), (DONE_LABEL, DONE_INDEX)]
        .into_iter()
        .map(|(text, index)| Button {
            text: text.to_owned(),
            callback_data: callback::encode(Action::Recover, id, index),
        })
        .collect()
}

/// The decision for one tap: the data, the card as stored, and where the tap happened. It reads no store.
pub(crate) fn decide_recover(data: Option<&str>, card: Option<&CardRow>, tap: &Tap) -> RecoverDecision {
    let Some(cb) = data.and_then(callback::parse) else { return RecoverDecision::Handled };
    let (Some(card), Ok(card_id)) = (card, i64::try_from(cb.card_id)) else { return RecoverDecision::Handled };
    let here = cb.action == Action::Recover
        && card.id == card_id
        && card.kind == RECOVER
        && card.payload == RECOVER_PAYLOAD
        && card.state == "open"
        && card_here(card, tap);
    let choice = match cb.index {
        RECOVER_INDEX => Choice::Recover,
        LEAVE_INDEX => Choice::Leave,
        DONE_INDEX => Choice::Done,
        _ => return RecoverDecision::Handled,
    };
    if here { RecoverDecision::Take { card_id, choice } } else { RecoverDecision::Handled }
}

/// True when a tap may still act: the task is open and still waits for a recovery decision.
pub(crate) fn still_needed(task: &TaskRecord) -> bool {
    offer(task.lifecycle, task.recovery) == Offer::Card
}

/// The toast and the topic line for the result of a recover. It reads no store.
pub(crate) fn recover_reply(done: &Result<Recovered, AppError>) -> (&'static str, &'static str) {
    match done {
        Ok(Recovered::Session(a)) if a.resumed => (ANSWER_RECOVERING, LINE_RECOVERING),
        Ok(Recovered::Session(_)) => (ANSWER_STALE, LINE_RUNNING),
        Ok(_) => (ANSWER_FAILED, LINE_FAILED),
        Err(AppError::TaskDone) => (ANSWER_STALE, LINE_STALE),
        Err(_) => (ANSWER_FAILED, LINE_FAILED),
    }
}

/// One redacted line per task, at most `LIST_MAX`.
pub(crate) fn list_lines(tasks: &[TaskRecord]) -> Vec<Outgoing> {
    tasks.iter().take(LIST_MAX).map(|t| Outgoing::new(&format!("{}  {}", t.short_id, list_title(&t.title)))).collect()
}

/// The text of the General list: a count, one line per task, the cap line and a footer. Each line is redacted alone.
pub(crate) fn list_text(lines: &[Outgoing], total: usize) -> Outgoing {
    let head = Outgoing::new(&format!("{total} task(s) need recovery:"));
    let mut all = vec![head]; // no-mut: the parts are pushed below
    all.extend(lines.iter().cloned());
    if total > lines.len() {
        all.push(Outgoing::new(&format!("and {} more", total.saturating_sub(lines.len()))));
    }
    all.push(Outgoing::new(LIST_FOOT));
    Outgoing::lines(&all)
}

impl Handler {
    /// `/recover`: the list in General, the card or a plain line in a task topic.
    pub(crate) fn recover_command(&self, thread: Option<i64>, unlinked: bool) {
        let to = To::Thread(thread.unwrap_or(GENERAL));
        match thread {
            Some(thread) if !unlinked => self.recover_card(&to, thread),
            _ => self.recover_list(&to),
        }
    }

    fn recover_list(&self, to: &To<'_>) {
        let Ok(Recovered::Summary(tasks)) = self.state.tasks().recover_task("", RecoverAction::Report) else {
            return self.say(to, FAILED);
        };
        if tasks.is_empty() {
            return self.say(to, NONE_LINE);
        }
        self.say_redacted(to, &list_text(&list_lines(&tasks), tasks.len()));
    }

    pub(crate) fn recover_card(&self, to: &To<'_>, thread: i64) {
        let id = match self.store.task_of_thread(&ids::surface(self.chat_id, thread)) {
            Ok(Some(id)) => id,
            Ok(None) => return self.say(to, NO_TASK),
            Err(_) => return (self.log)("telegram: the topic lookup failed"),
        };
        let Ok(task) = self.state.tasks().get_task(&id) else { return self.say(to, FAILED) };
        if offer(task.lifecycle, task.recovery) == Offer::Plain {
            return self.say(to, NOT_NEEDED);
        }
        let at = ids::surface(self.chat_id, thread);
        let made = self.store.card_create(task.id.as_str(), RECOVER, &at, RECOVER_PAYLOAD, now_ms());
        let Ok(card_id) = made else { return self.say(to, FAILED) };
        if !self.notify.card(thread, CARD_TEXT, &keyboard_json(&buttons(card_id)), card_id) {
            (self.log)("telegram: a card could not be queued");
        }
    }

    /// A tap on a recover card, after the allowlist. The caller found the card.
    pub(crate) fn recover_tap(&self, cb: &CallbackFacts, card: &CardRow, tap: &Tap) {
        let RecoverDecision::Take { card_id, choice } = decide_recover(cb.data.as_deref(), Some(card), tap) else {
            return self.answer(cb, ANSWER_HANDLED);
        };
        let taken = self.store.card_take(card_id, &tapped(cb.chat_id, &card.surface.thread, cb.message_id));
        let row = match taken {
            Ok(Some(row)) => row,
            Ok(None) => return self.answer(cb, ANSWER_HANDLED),
            Err(_) => {
                (self.log)("telegram: the card take failed");
                return self.answer(cb, ANSWER_FAILED);
            }
        };
        self.clear_buttons(cb.chat_id, cb.message_id);
        let Some(thread) = card_thread(&row) else { return self.answer(cb, ANSWER_FAILED) };
        let to = To::Thread(thread);
        if choice == Choice::Leave {
            self.answer(cb, ANSWER_LEFT);
            return self.say(&to, LINE_LEFT);
        }
        let tasks = self.state.tasks();
        if !tasks.get_task(&row.task_id).is_ok_and(|t| still_needed(&t)) {
            self.answer(cb, ANSWER_STALE);
            return self.say(&to, LINE_STALE);
        }
        if choice == Choice::Recover {
            let (answer, line) = recover_reply(&tasks.recover_task(&row.task_id, RecoverAction::Recover));
            self.answer(cb, answer);
            return self.say(&to, line);
        }
        match tasks.complete_if_interrupted(&row.task_id) {
            Ok(Closed::Done(m)) => {
                self.answer(cb, ANSWER_DONE);
                self.say(&to, if m.changed { DONE } else { ALREADY_DONE });
            }
            Ok(Closed::NotNeeded) => {
                self.answer(cb, ANSWER_STALE);
                self.say(&to, LINE_STALE);
            }
            Err(e) => {
                self.answer(cb, ANSWER_FAILED);
                self.say(&to, lifecycle_error(&e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_core::state::Recovery as R;

    fn card(state: &str) -> CardRow {
        CardRow {
            id: 4,
            task_id: "t".into(),
            kind: RECOVER.into(),
            surface: ids::surface(5, 7),
            message: Some(ids::message(90)),
            payload: RECOVER_PAYLOAD.into(),
            state: state.into(),
            created_at: 1,
        }
    }

    const TAP: Tap = Tap { chat_id: 5, thread_id: Some(7), message_id: 90 };

    #[test]
    fn the_buttons_are_in_order_with_their_data() {
        let b = buttons(4);
        let got: Vec<(&str, &str)> = b.iter().map(|b| (b.text.as_str(), b.callback_data.as_str())).collect();
        assert_eq!(got, [("Recover & Continue", "c:4:0"), ("Leave Paused", "c:4:1"), ("Mark Done", "c:4:2")]);
        for (button, choice) in b.iter().zip([Choice::Recover, Choice::Leave, Choice::Done]) {
            assert_eq!(
                decide_recover(Some(&button.callback_data), Some(&card("open")), &TAP),
                RecoverDecision::Take { card_id: 4, choice }
            );
        }
    }

    #[test]
    fn every_other_tap_is_handled() {
        let open = card("open");
        let wrong = [
            (Some("c:4:3"), Some(&open), TAP),
            (Some("c:5:0"), Some(&open), TAP),
            (Some("r:4:0"), Some(&open), TAP),
            (Some("p:4:0"), Some(&open), TAP),
            (Some("junk"), Some(&open), TAP),
            (None, Some(&open), TAP),
            (Some("c:4:0"), None, TAP),
            (Some("c:4:0"), Some(&open), Tap { chat_id: 6, ..TAP }),
            (Some("c:4:0"), Some(&open), Tap { thread_id: Some(8), ..TAP }),
            (Some("c:4:0"), Some(&open), Tap { thread_id: None, ..TAP }),
            (Some("c:4:0"), Some(&open), Tap { message_id: 91, ..TAP }),
        ];
        for (data, c, tap) in wrong {
            assert_eq!(decide_recover(data, c, &tap), RecoverDecision::Handled, "{data:?} {tap:?}");
        }
        for state in ["used", "cancelled"] {
            assert_eq!(decide_recover(Some("c:4:0"), Some(&card(state)), &TAP), RecoverDecision::Handled);
        }
        let unsent = CardRow { message: None, ..open.clone() };
        assert_eq!(decide_recover(Some("c:4:0"), Some(&unsent), &TAP), RecoverDecision::Handled);
        let other = CardRow { payload: "[\"ls\"]".into(), ..open };
        assert_eq!(decide_recover(Some("c:4:0"), Some(&other), &TAP), RecoverDecision::Handled);
    }

    #[test]
    fn only_an_open_interrupted_task_gets_a_card() {
        let lifecycles = [Lifecycle::Open, Lifecycle::Done, Lifecycle::Archived];
        for l in lifecycles {
            for r in [R::None, R::Resumable, R::InterruptedWork, R::Recovering] {
                let want = if l == Lifecycle::Open && r == R::InterruptedWork { Offer::Card } else { Offer::Plain };
                assert_eq!(offer(l, r), want, "{l:?} {r:?}");
            }
        }
    }

    #[test]
    fn the_list_names_each_task_and_caps_with_a_count() {
        let line = |n: u32| Outgoing::new(&format!("a{n}  title {n}"));
        let two = list_text(&[line(1), line(2)], 2);
        assert_eq!(two.as_str(), format!("2 task(s) need recovery:\na1  title 1\na2  title 2\n{LIST_FOOT}"));
        let lines: Vec<Outgoing> = (0..20).map(line).collect();
        let many = list_text(&lines, 23);
        let shown: Vec<&str> = many.as_str().lines().collect();
        assert_eq!(shown.len(), 23);
        assert_eq!(shown[0], "23 task(s) need recovery:");
        assert_eq!(shown[21], "and 3 more");
        assert_eq!(shown[22], LIST_FOOT);
    }

    #[test]
    fn the_card_text_and_lines_are_plain_and_short() {
        assert_eq!(CARD_TEXT, "This task was interrupted while Claude was working.");
        for line in ALL {
            assert!(!line.contains('\u{2014}') && !line.contains('\u{b7}'), "{line}");
            assert!(line.split(['.', ':']).all(|s| s.split_whitespace().count() <= 20), "{line}");
        }
    }

    #[test]
    fn each_recover_outcome_has_one_true_line() {
        use lobstah_tasks::Attached;
        let session = |resumed| {
            Ok(Recovered::Session(Attached {
                task_id: lobstah_core::ids::TaskId::from_bytes([1; 16]),
                tmux_session: lobstah_core::ids::SessionName::parse("s").unwrap(),
                runtime_id: lobstah_core::ids::RuntimeId::from_bytes([2; 16]),
                resumed,
            }))
        };
        assert_eq!(recover_reply(&session(true)), (ANSWER_RECOVERING, LINE_RECOVERING));
        assert_eq!(recover_reply(&session(false)), (ANSWER_STALE, LINE_RUNNING));
        assert_eq!(recover_reply(&Err(AppError::TaskDone)), (ANSWER_STALE, LINE_STALE));
        assert_eq!(recover_reply(&Err(AppError::Runtime)), (ANSWER_FAILED, LINE_FAILED));
        assert_eq!(recover_reply(&Err(AppError::RecoveryRequired)), (ANSWER_FAILED, LINE_FAILED));
    }
}
