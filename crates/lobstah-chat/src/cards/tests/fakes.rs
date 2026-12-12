//! The fakes. Each can be told to fail, and the store rejects like the real one.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use lobstah_core::channel::Outgoing;
use lobstah_core::channel::button::Action;
use lobstah_core::channel::ids::{ActionId, AreaId, ChannelName, MessageId, ThreadId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_core::ids::TaskId;
use lobstah_tasks::{AppError, CardRow, InteractionRow, NewInteraction, Opened, Outcome, Target};

use crate::cards::store::KeyboardOf;
use crate::cards::{CardStore, Config, Env, Permission, Side, Wire};
use crate::fanout::Cards;

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) const NOW: i64 = 10;

pub(super) fn name(n: &'static str) -> ChannelName {
    ChannelName::from_static(n)
}

pub(super) fn surface(n: &'static str) -> SurfaceRef {
    SurfaceRef { channel: name(n), area: AreaId::from_number(9), thread: ThreadId::from_number(3) }
}

pub(super) fn message(n: &'static str, id: i64) -> MessageRef {
    MessageRef { surface: surface(n), id: MessageId::from_number(id) }
}

pub(super) fn task() -> TaskId {
    TaskId::from_bytes([1; 16])
}

/// A pending permission row at area 9, thread 3, message 77.
pub(super) fn row(id: i64) -> InteractionRow {
    InteractionRow {
        id,
        task_id: task().as_str().to_owned(),
        session_id: "s".to_owned(),
        kind: "permission".to_owned(),
        state: "pending".to_owned(),
        answer: None,
        area: Some(AreaId::from_number(9)),
        thread: Some(ThreadId::from_number(3)),
        message: Some(MessageId::from_number(77)),
        cleared: false,
        expires_at: 1000,
    }
}

/// A pending row of the given kind at the same place as `row`.
pub(super) fn kind_row(id: i64, kind: &str) -> InteractionRow {
    InteractionRow { kind: kind.to_owned(), ..row(id) }
}

/// Every fault is off by default.
#[derive(Default)]
pub(super) struct Faults {
    pub no_surface: bool,
    pub open: bool,
    pub note: bool,
    pub expire: bool,
    pub read: bool,
    pub resolve: bool,
    pub take: bool,
    pub count: bool,
    pub enqueue: bool,
}

#[derive(Default)]
pub(super) struct Store {
    /// The channel of each row.
    pub rows: Mutex<Vec<(String, InteractionRow)>>,
    pub calls: Mutex<Vec<String>>,
    pub faults: Mutex<Faults>,
    /// The channel, text and stored keyboard of each opened card.
    pub opened: Mutex<Vec<(String, String, String)>>,
    pub notes: Mutex<Vec<String>>,
    pub queued: Mutex<Vec<String>>,
    pub ended: Mutex<Vec<InteractionRow>>,
    /// The stored option count of each question row.
    pub options: Mutex<Vec<(i64, i64)>>,
    /// The chosen option of each resolved question row.
    pub choices: Mutex<Vec<(i64, i64)>>,
    pub surface_of: Option<SurfaceRef>,
}

impl Store {
    pub fn with(rows: Vec<(&str, InteractionRow)>) -> Arc<Self> {
        let rows = rows.into_iter().map(|(c, r)| (c.to_owned(), r)).collect();
        Arc::new(Self { rows: Mutex::new(rows), surface_of: Some(surface("chat-a")), ..Self::default() })
    }
    pub fn fault(&self, f: impl FnOnce(&mut Faults)) {
        f(&mut lock(&self.faults));
    }
    pub fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }
    pub fn state(&self, id: i64) -> Option<(String, Option<String>)> {
        lock(&self.rows).iter().find(|(_, r)| r.id == id).map(|(_, r)| (r.state.clone(), r.answer.clone()))
    }
    pub fn count(&self, id: i64, n: i64) {
        lock(&self.options).push((id, n));
    }
    fn log(&self, line: String) {
        lock(&self.calls).push(line);
    }
    fn down<T>(&self, on: bool, ok: T) -> Result<T, AppError> {
        if on { Err(AppError::Storage) } else { Ok(ok) }
    }
}

impl Store {
    fn open(&self, kind: &str, new: &NewInteraction<'_>, text: &Outgoing, kb: KeyboardOf<'_>) -> Result<i64, AppError> {
        self.down(lock(&self.faults).open, ())?;
        let id = i64::try_from(lock(&self.rows).len()).unwrap_or(0) + 1;
        let row = InteractionRow {
            area: new.area.cloned(),
            thread: new.thread.cloned(),
            expires_at: new.expires_at,
            ..kind_row(id, kind)
        };
        lock(&self.rows).push((new.channel.as_str().to_owned(), row));
        lock(&self.opened).push((new.channel.as_str().to_owned(), text.as_str().to_owned(), kb(id)));
        Ok(id)
    }
    fn note(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.down(lock(&self.faults).note, ())?;
        lock(&self.notes).push(format!("{} {}", new.channel, text.as_str()));
        Ok(1)
    }
    /// One conditional update, as the real store has it. A pending row past its expiry becomes `expired`, then loses.
    /// `kind` binds the update to a kind.
    fn win(&self, id: i64, kind: Option<&str>, now: i64, set: impl FnOnce(&mut InteractionRow)) -> bool {
        let mut rows = lock(&self.rows); // no-mut: the guard is written through
        let Some((_, r)) = rows.iter_mut().find(|(_, r)| r.id == id) else { return false };
        if r.state != "pending" {
            return false;
        }
        if now >= r.expires_at {
            r.state = "expired".to_owned();
            return false;
        }
        if kind.is_some_and(|k| r.kind != k) {
            return false;
        }
        r.state = "resolved".to_owned();
        set(r);
        true
    }
}

impl CardStore for Store {
    fn surface_of(&self, channel: &ChannelName, _: &str) -> Option<SurfaceRef> {
        self.log(format!("surface {channel}"));
        self.surface_of.clone().filter(|s| &s.channel == channel && !lock(&self.faults).no_surface)
    }
    fn open_permission(&self, new: &NewInteraction<'_>, text: &Outgoing, kb: KeyboardOf<'_>) -> Result<i64, AppError> {
        self.open("permission", new, text, kb)
    }
    fn note_permission(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.note(new, text)
    }
    fn open_question(
        &self,
        new: &NewInteraction<'_>,
        payload: &str,
        text: &Outgoing,
        kb: KeyboardOf<'_>,
    ) -> Result<i64, AppError> {
        let id = self.open("question", new, text, kb)?;
        lock(&self.options).push((id, i64::try_from(payload.matches("\"label\":").count()).unwrap_or(0)));
        Ok(id)
    }
    fn note_question(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.note(new, text)
    }
    fn open_plan(&self, new: &NewInteraction<'_>, text: &Outgoing, kb: KeyboardOf<'_>) -> Result<i64, AppError> {
        self.open("plan", new, text, kb)
    }
    fn note_plan(&self, new: &NewInteraction<'_>, text: &Outgoing) -> Result<i64, AppError> {
        self.note(new, text)
    }
    fn row(&self, channel: &ChannelName, id: i64) -> Result<Option<InteractionRow>, AppError> {
        self.log(format!("row {channel} {id}"));
        self.down(lock(&self.faults).read, ())?;
        let found = lock(&self.rows).iter().find(|(c, r)| c == channel.as_str() && r.id == id).map(|(_, r)| r.clone());
        Ok(found)
    }
    fn choice_of(&self, id: i64) -> Result<Option<i64>, AppError> {
        // A row that was never resolved through `resolve_choice` has no stored choice, as in the real store.
        Ok(lock(&self.choices).iter().find(|(i, _)| *i == id).map(|(_, c)| *c))
    }
    fn resolve(&self, id: i64, answer: &str, by: &str, now: i64) -> Result<bool, AppError> {
        self.log(format!("resolve {id} {answer} {by}"));
        self.down(lock(&self.faults).resolve, ())?;
        Ok(self.win(id, None, now, |r| r.answer = Some(answer.to_owned())))
    }
    fn resolve_plan(&self, id: i64, answer: &str, by: &str, now: i64) -> Result<bool, AppError> {
        self.log(format!("resolve_plan {id} {answer} {by}"));
        self.down(lock(&self.faults).resolve, ())?;
        if answer != "allow" && answer != "deny" {
            return Ok(false);
        }
        Ok(self.win(id, Some("plan"), now, |r| r.answer = Some(answer.to_owned())))
    }
    fn option_count(&self, id: i64) -> Result<Option<i64>, AppError> {
        self.down(lock(&self.faults).count, ())?;
        let is_question = lock(&self.rows).iter().any(|(_, r)| r.id == id && r.kind == "question");
        let count = lock(&self.options).iter().find(|(i, _)| *i == id).map(|(_, n)| *n);
        Ok(count.filter(|_| is_question))
    }
    fn resolve_choice(&self, id: i64, index: i64, by: &str, now: i64) -> Result<bool, AppError> {
        self.log(format!("resolve_choice {id} {index} {by}"));
        self.down(lock(&self.faults).resolve, ())?;
        let count = self.option_count(id)?.unwrap_or(0);
        if index < 0 || index >= count {
            return Ok(false);
        }
        let won = self.win(id, Some("question"), now, |_| ());
        if won {
            lock(&self.choices).push((id, index));
        }
        Ok(won)
    }
    fn expire(&self, channel: &ChannelName, now: i64) -> Result<usize, AppError> {
        self.down(lock(&self.faults).expire, ())?;
        let mut rows = lock(&self.rows); // no-mut: the guard is written through
        let due = rows.iter_mut().filter(|(c, r)| c == channel.as_str() && r.state == "pending" && now >= r.expires_at);
        Ok(due.map(|(_, r)| r.state = "expired".to_owned()).count())
    }
    fn pending_of(&self, channel: &ChannelName, id: i64) -> Result<Option<(String, String, i64)>, AppError> {
        let rows = lock(&self.rows);
        let found = rows.iter().find(|(c, r)| c == channel.as_str() && r.id == id && r.state == "pending");
        Ok(found.map(|(_, r)| (r.task_id.clone(), r.session_id.clone(), 5)))
    }
    fn hand_over(&self, id: i64, _: i64) -> Result<bool, AppError> {
        self.log(format!("hand_over {id}"));
        Ok(true)
    }
    fn take_ended(&self, _: &ChannelName, _: i64) -> Result<Vec<InteractionRow>, AppError> {
        self.down(lock(&self.faults).take, ())?;
        Ok(std::mem::take(&mut *lock(&self.ended)))
    }
    fn enqueue_direct(&self, to: &Target, text: &Outgoing, _: i64) -> Result<(), AppError> {
        self.down(lock(&self.faults).enqueue, ())?;
        let at = to.thread.as_ref().map_or("-", ThreadId::as_str).to_owned();
        lock(&self.queued).push(format!("{} {at} {}", to.channel, text.as_str()));
        Ok(())
    }
}

/// A side whose action id is `<Action>:<card>:<index>` and whose stored keyboard is `label=id|label=id`.
pub(super) struct FakeSide(pub ChannelName);

impl Side for FakeSide {
    fn name(&self) -> &ChannelName {
        &self.0
    }
    fn label(&self) -> &str {
        self.0.as_str()
    }
    fn place(&self, at: &SurfaceRef) -> Option<(Option<AreaId>, Option<ThreadId>)> {
        Some((Some(at.area.clone()), Some(at.thread.clone())))
    }
    fn action(&self, action: Action, card: u64, index: u32) -> Option<ActionId> {
        ActionId::parse(&format!("{action:?}:{card}:{index}")).ok()
    }
    fn read(&self, id: &ActionId) -> Option<(Action, u64, u32)> {
        let mut parts = id.as_str().split(':'); // no-mut: next() advances the iterator
        let action = match parts.next()? {
            "Perm" => Action::Perm,
            "Question" => Action::Question,
            "Run" => Action::Run,
            "Recover" => Action::Recover,
            _ => return None,
        };
        Some((action, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
    }
    fn keyboard(&self, buttons: &[(&str, &ActionId)]) -> String {
        buttons.iter().map(|(t, a)| format!("{t}={a}")).collect::<Vec<_>>().join("|")
    }
    fn ended(&self, row: &InteractionRow) -> Option<(MessageRef, Target)> {
        let (area, thread) = (row.area.clone()?, row.thread.clone()?);
        let surface = SurfaceRef { channel: self.0.clone(), area: area.clone(), thread: thread.clone() };
        let to = Target { channel: self.0.clone(), area: Some(area), thread: Some(thread) };
        Some((MessageRef { surface, id: row.message.clone()? }, to))
    }
}

/// The log lines and wake count of one flow.
#[derive(Default)]
pub(super) struct Seen {
    pub log: Arc<Mutex<Vec<String>>>,
    pub wakes: Arc<AtomicUsize>,
}

impl Seen {
    pub fn env(&self) -> Env {
        let (log, wakes) = (Arc::clone(&self.log), Arc::clone(&self.wakes));
        Env {
            now_ms: || NOW,
            log: Box::new(move |l| lock(&log).push(l.to_owned())),
            wake: Box::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            }),
        }
    }
    pub fn lines(&self) -> Vec<String> {
        lock(&self.log).clone()
    }
}

pub(super) fn cfg() -> Config {
    Config { enabled: true, expiry_ms: 600_000, presence_window_s: 30 }
}

pub(super) fn flow(chan: &'static str, store: &Arc<Store>, seen: &Seen) -> Permission {
    let store = Arc::clone(store) as Arc<dyn CardStore>;
    Permission::new(Arc::new(FakeSide(name(chan))), store, cfg(), seen.env())
}

/// A wire that records each reply. `turn_ok` false makes the turn update fail.
pub(super) struct FakeWire {
    pub events: Mutex<Vec<String>>,
    pub turn_ok: bool,
}

impl FakeWire {
    pub fn new() -> Self {
        Self { events: Mutex::new(Vec::new()), turn_ok: true }
    }
    pub fn failing() -> Self {
        Self { events: Mutex::new(Vec::new()), turn_ok: false }
    }
    pub fn events(&self) -> Vec<String> {
        lock(&self.events).clone()
    }
}

impl Wire for FakeWire {
    fn answer(&self, line: &str) {
        lock(&self.events).push(format!("answer {line}"));
    }
    fn clear(&self) {
        lock(&self.events).push("clear".to_owned());
    }
    fn say(&self, row: &InteractionRow, line: &str) {
        lock(&self.events).push(format!("say {} {line}", row.id));
    }
    fn say_card(&self, card: &CardRow, line: &str) {
        lock(&self.events).push(format!("say_card {} {line}", card.id));
    }
    fn turn_answered(&self, task_id: &str) -> bool {
        lock(&self.events).push(format!("turn {task_id}"));
        self.turn_ok
    }
    fn question_answered(&self, task_id: &str) -> bool {
        lock(&self.events).push(format!("question_turn {task_id}"));
        self.turn_ok
    }
}

pub(super) use super::fake_channel::FakeChannel;

/// A `Cards` that gives scripted outcomes for scripted ids and counts its calls.
pub(super) struct Scripted {
    pub opens: Option<Opened>,
    pub outcomes: Vec<(i64, Outcome)>,
    pub asked: AtomicUsize,
}

impl Cards for Scripted {
    fn permission_requested(&self, _: &TaskId, _: &str, _: &str, _: &str) -> Option<Opened> {
        self.opens
    }
    fn question_requested(&self, _: &TaskId, _: &str, _: &str, _: &[(String, String)]) -> Option<Opened> {
        self.opens
    }
    fn plan_requested(&self, _: &TaskId, _: &str, _: &str, _: &str) -> Option<Opened> {
        self.opens
    }
    fn interaction_outcome(&self, id: i64) -> Outcome {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.outcomes.iter().find(|(i, _)| *i == id).map_or(Outcome::NoDecision, |(_, o)| *o)
    }
}
