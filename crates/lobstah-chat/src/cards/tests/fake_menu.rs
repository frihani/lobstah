//! The fakes of the run menu and reopen cards. The store rejects what the real card store rejects.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::ids::{ActionId, AreaId, ChannelName, MessageId, ThreadId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_core::ids::{RuntimeId, SessionName, TaskId};
use lobstah_core::state::Recovery;
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, Attached, CardRow, Recovered, Sent, Target};

use super::fakes::{FakeSide, lock, name};
use crate::cards::{Desk, MarkDone, Menu, MenuStore, Tap};

/// Every fault is off by default, as in the real store.
#[derive(Default)]
pub(super) struct MenuFaults {
    pub find: bool,
    pub take: bool,
    pub create: bool,
    pub cancel: bool,
    pub enqueue: bool,
}

/// A card store with the rules of the real one: the channel binds every read and write, a take needs an open card
/// at the same place and message, a new card needs a known task, and a queued card needs a stored card.
#[derive(Default)]
pub(super) struct Cards {
    pub rows: Mutex<Vec<CardRow>>,
    pub tasks: Vec<String>,
    /// The channel, text and stored keyboard of each queued card.
    pub queued: Mutex<Vec<String>>,
    pub faults: Mutex<MenuFaults>,
}

impl Cards {
    pub fn new(tasks: &[&str]) -> Arc<Self> {
        Arc::new(Self { tasks: tasks.iter().map(|t| (*t).to_owned()).collect(), ..Self::default() })
    }
    pub fn fault(&self, f: impl FnOnce(&mut MenuFaults)) {
        f(&mut lock(&self.faults));
    }
    pub fn add(&self, card: CardRow) {
        lock(&self.rows).push(card);
    }
    pub fn get(&self, id: i64) -> Option<CardRow> {
        lock(&self.rows).iter().find(|c| c.id == id).cloned()
    }
    /// The sender confirms the send: the card now shows at this message.
    pub fn show(&self, id: i64, message: i64) {
        if let Some(c) = lock(&self.rows).iter_mut().find(|c| c.id == id) {
            c.message = Some(MessageId::from_number(message));
        }
    }
    pub fn queued(&self) -> Vec<String> {
        lock(&self.queued).clone()
    }
}

fn down(on: bool) -> Result<(), AppError> {
    if on { Err(AppError::Storage) } else { Ok(()) }
}

impl MenuStore for Cards {
    fn create(&self, task_id: &str, kind: &str, at: &SurfaceRef, payload: &str, now_ms: i64) -> Result<i64, AppError> {
        down(lock(&self.faults).create)?;
        if !self.tasks.iter().any(|t| t == task_id) {
            return Err(AppError::Storage);
        }
        let mut rows = lock(&self.rows); // no-mut: the guard is written through
        let id = rows.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        rows.push(CardRow {
            id,
            task_id: task_id.to_owned(),
            kind: kind.to_owned(),
            surface: at.clone(),
            message: None,
            payload: payload.to_owned(),
            state: "open".to_owned(),
            created_at: now_ms,
        });
        Ok(id)
    }
    fn find(&self, channel: &ChannelName, id: i64) -> Result<Option<CardRow>, AppError> {
        down(lock(&self.faults).find)?;
        Ok(lock(&self.rows).iter().find(|c| c.id == id && &c.surface.channel == channel).cloned())
    }
    fn take(&self, id: i64, at: &MessageRef) -> Result<Option<CardRow>, AppError> {
        down(lock(&self.faults).take)?;
        let mut rows = lock(&self.rows); // no-mut: the guard is written through
        let hit = rows.iter_mut().find(|c| {
            c.id == id
                && c.surface.channel == at.surface.channel
                && c.state == "open"
                && c.surface.area == at.surface.area
                && c.surface.thread == at.surface.thread
                && c.message.as_ref() == Some(&at.id)
        });
        Ok(hit.map(|c| {
            c.state = "used".to_owned();
            c.clone()
        }))
    }
    fn cancel_open(&self, channel: &ChannelName, task_id: &str, kind: &str) -> Result<Vec<CardRow>, AppError> {
        down(lock(&self.faults).cancel)?;
        let mut rows = lock(&self.rows); // no-mut: the guard is written through
        let hit = rows
            .iter_mut()
            .filter(|c| &c.surface.channel == channel && c.task_id == task_id && c.kind == kind && c.state == "open");
        Ok(hit
            .map(|c| {
                c.state = "cancelled".to_owned();
                c.clone()
            })
            .collect())
    }
    fn enqueue_card(&self, to: &Target, text: &Outgoing, keyboard: &str, card_id: i64, _: i64) -> Result<(), AppError> {
        down(lock(&self.faults).enqueue)?;
        if self.get(card_id).is_none_or(|c| c.surface.channel != to.channel) {
            return Err(AppError::Storage);
        }
        lock(&self.queued).push(format!("{} {} {keyboard}", to.channel, text.as_str()));
        Ok(())
    }
}

/// The use cases and the direct calls of the tool, scripted. The defaults are the plain success of each.
pub(super) struct FakeDesk {
    pub commands: Vec<String>,
    pub recent_fails: bool,
    pub run_err: Option<fn() -> AppError>,
    pub reopen_with: fn() -> Result<Option<Sent>, AppError>,
    pub lifecycle: Option<Lifecycle>,
    /// The state of the task for a recover card: `None` is a failed lookup.
    pub state: Option<(Lifecycle, Recovery)>,
    /// The tasks of the recover list: `None` is a failed read.
    pub listed: Option<Vec<(String, String)>>,
    /// The task ids the store holds: any other selector is not found.
    pub known: Vec<&'static str>,
    pub recover_with: fn() -> Result<Recovered, AppError>,
    pub done_with: fn() -> MarkDone,
    pub calls: Mutex<Vec<String>>,
    pub logs: Mutex<Vec<String>>,
}

impl FakeDesk {
    pub fn new(commands: &[&str]) -> Self {
        Self {
            commands: commands.iter().map(|c| (*c).to_owned()).collect(),
            recent_fails: false,
            run_err: None,
            reopen_with: || Ok(Some(Sent::Queued { pending: 1 })),
            lifecycle: Some(Lifecycle::Archived),
            state: Some((Lifecycle::Open, Recovery::InterruptedWork)),
            listed: Some(Vec::new()),
            known: vec!["t"],
            recover_with: || Ok(Recovered::Session(session(true))),
            done_with: || MarkDone::Done("Task marked done."),
            calls: Mutex::new(Vec::new()),
            logs: Mutex::new(Vec::new()),
        }
    }
    pub fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }
    pub fn logs(&self) -> Vec<String> {
        lock(&self.logs).clone()
    }
    fn call(&self, line: String) {
        lock(&self.calls).push(line);
    }
}

impl Desk for FakeDesk {
    fn recent_commands(&self, task_id: &str, max: usize) -> Result<Vec<String>, AppError> {
        self.call(format!("recent {task_id} {max}"));
        if self.recent_fails { Err(AppError::Storage) } else { Ok(self.commands.iter().take(max).cloned().collect()) }
    }
    fn run_command(&self, task_id: &str, command: &str) -> Result<(), AppError> {
        self.call(format!("run {task_id} {command}"));
        self.run_err.map_or(Ok(()), |e| Err(e()))
    }
    fn reopen(&self, task_id: &str, text: &str) -> Result<Option<Sent>, AppError> {
        self.call(format!("reopen {task_id} {text}"));
        (self.reopen_with)()
    }
    fn lifecycle(&self, selector: &str) -> Result<(String, Lifecycle), AppError> {
        self.lifecycle.map(|l| (selector.to_owned(), l)).ok_or(AppError::NotFound)
    }
    fn recovery(&self, selector: &str) -> Result<(String, Lifecycle, Recovery), AppError> {
        self.call(format!("recovery {selector}"));
        if !self.known.contains(&selector) {
            return Err(AppError::NotFound);
        }
        self.state.map(|(l, r)| (selector.to_owned(), l, r)).ok_or(AppError::NotFound)
    }
    fn interrupted(&self) -> Result<Vec<(String, String)>, AppError> {
        self.call("interrupted".to_owned());
        self.listed.clone().ok_or(AppError::Storage)
    }
    fn recover(&self, task_id: &str) -> Result<Recovered, AppError> {
        self.call(format!("recover {task_id}"));
        (self.recover_with)()
    }
    fn mark_done(&self, task_id: &str) -> MarkDone {
        self.call(format!("mark_done {task_id}"));
        (self.done_with)()
    }
    fn clear_card(&self, card: &CardRow) {
        self.call(format!("clear_card {}", card.id));
    }
    fn log_line(&self, line: &str) {
        lock(&self.logs).push(line.to_owned());
    }
}

/// The attached session the recover use case returns.
pub(super) fn session(resumed: bool) -> Attached {
    Attached {
        task_id: TaskId::from_bytes([1; 16]),
        tmux_session: SessionName::parse("s").unwrap(),
        runtime_id: RuntimeId::from_bytes([2; 16]),
        resumed,
    }
}

/// A menu of the channel over the store. The wake count shows in `wakes`.
pub(super) fn menu(chan: &'static str, store: &Arc<Cards>, wakes: &Arc<AtomicUsize>) -> Menu {
    let wakes = Arc::clone(wakes);
    let wake = Box::new(move || {
        wakes.fetch_add(1, Ordering::SeqCst);
    });
    Menu::new(Arc::new(FakeSide(name(chan))), Arc::clone(store) as Arc<dyn MenuStore>, || 10, wake)
}

/// The place and message of a tap or a card in the channel: chat `area`, topic `thread`, message `msg`.
pub(super) fn at(chan: &'static str, area: i64, thread: i64, msg: i64) -> MessageRef {
    let surface =
        SurfaceRef { channel: name(chan), area: AreaId::from_number(area), thread: ThreadId::from_number(thread) };
    MessageRef { surface, id: MessageId::from_number(msg) }
}

/// The place of the card of the channel at chat 5, topic 7.
pub(super) fn place(chan: &'static str) -> SurfaceRef {
    at(chan, 5, 7, 0).surface
}

/// A card of task `t` at chat 5, topic 7, message 90, in channel `chat-a`.
pub(super) fn card(kind: &str, state: &str, payload: &str) -> CardRow {
    CardRow {
        id: 4,
        task_id: "t".into(),
        kind: kind.into(),
        surface: place("chat-a"),
        message: Some(MessageId::from_number(90)),
        payload: payload.into(),
        state: state.into(),
        created_at: 1,
    }
}

/// A tap on the action id `text` at the message.
pub(super) fn tap(text: &str, on: Option<MessageRef>) -> Tap {
    Tap { action: ActionId::parse(text).unwrap(), on }
}
