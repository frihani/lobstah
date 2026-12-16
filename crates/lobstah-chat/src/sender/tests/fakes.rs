//! A fake channel, a fake store and a fake clock. The clock moves only when the loop rests.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::ids::{AreaId, ChannelName, MessageId, ThreadId};
use lobstah_core::channel::{Outgoing, Phase, Title};
use lobstah_delivery::{
    Channel, CommandSpec, DeliveryError, FileRef, Limits, MessageRef, Outbound, SurfaceRef, Urgency,
};
use lobstah_tasks::SurfaceRow;

use super::store::{Queued, Store};
use crate::sender::{CardSend, LoopState, OutRow, Rest, RowKind, SendLoop};

pub(super) const FAKE: ChannelName = ChannelName::from_static("fake");

pub(super) fn at(thread: i64) -> SurfaceRef {
    SurfaceRef { channel: FAKE, area: AreaId::from_number(22), thread: ThreadId::from_number(thread) }
}

/// One call the loop made. `text` is the message text or the title.
#[derive(Clone, Debug)]
pub(super) struct Call {
    pub name: &'static str,
    pub thread: i64,
    pub text: String,
    pub alert: bool,
    pub card: bool,
    pub at_ms: i64,
}

pub(super) type Scripted = (&'static str, Result<(), DeliveryError>);

pub(super) struct FakeChannel {
    now: Arc<AtomicI64>,
    script: Mutex<VecDeque<Scripted>>,
    calls: Mutex<Vec<Call>>,
    threads: AtomicI64,
    limits: Limits,
}

fn refuse<V>() -> Result<V, DeliveryError> {
    Err(DeliveryError::Rejected("not used by the sender".to_owned()))
}

impl FakeChannel {
    fn record(&self, call: Call) -> Result<(), DeliveryError> {
        let name = call.name;
        self.calls.lock().unwrap().push(call);
        let mut script = self.script.lock().unwrap(); // no-mut: removes the answer it uses
        let hit = script.iter().position(|(m, _)| *m == name);
        hit.and_then(|i| script.remove(i)).map_or(Ok(()), |(_, r)| r)
    }

    fn call(&self, name: &'static str, to: &SurfaceRef, text: &str) -> Result<(), DeliveryError> {
        let thread = to.thread.as_str().parse().unwrap_or(0);
        let at_ms = self.now.load(Ordering::Relaxed);
        self.record(Call { name, thread, text: text.to_owned(), alert: false, card: false, at_ms })
    }
}

impl Channel for FakeChannel {
    fn name(&self) -> ChannelName {
        FAKE
    }
    fn limits(&self) -> &Limits {
        &self.limits
    }
    fn open_surface(&self, title: &Title, _icon: Icon) -> Result<SurfaceRef, DeliveryError> {
        let thread = self.threads.fetch_add(1, Ordering::Relaxed) + 1;
        self.call("open_surface", &at(thread), title.as_str())?;
        Ok(at(thread))
    }
    fn send(&self, to: &SurfaceRef, msg: &Outbound) -> Result<MessageRef, DeliveryError> {
        let thread = to.thread.as_str().parse().unwrap_or(0);
        let at_ms = self.now.load(Ordering::Relaxed);
        let (alert, card) = (msg.alert, msg.card.is_some());
        self.record(Call { name: "send", thread, text: msg.text.as_str().to_owned(), alert, card, at_ms })?;
        Ok(MessageRef { surface: to.clone(), id: MessageId::from_number(1) })
    }
    fn edit(&self, _at: &MessageRef, _msg: &Outbound) -> Result<(), DeliveryError> {
        refuse()
    }
    fn clear_buttons(&self, _at: &MessageRef, _urgency: Urgency) -> Result<(), DeliveryError> {
        refuse()
    }
    fn set_state(&self, _s: &SurfaceRef, _t: &Title, _i: Icon) -> Result<(), DeliveryError> {
        refuse()
    }
    fn retitle(&self, surface: &SurfaceRef, title: &Title) -> Result<(), DeliveryError> {
        self.call("retitle", surface, title.as_str())
    }
    fn close(&self, surface: &SurfaceRef) -> Result<(), DeliveryError> {
        self.call("close", surface, "")
    }
    fn delete(&self, surface: &SurfaceRef) -> Result<(), DeliveryError> {
        self.call("delete", surface, "")
    }
    fn reopen(&self, surface: &SurfaceRef) -> Result<(), DeliveryError> {
        self.call("reopen", surface, "")
    }
    fn typing(&self, _surface: &SurfaceRef) -> Result<(), DeliveryError> {
        refuse()
    }
    fn sync_commands(&self, _commands: &[CommandSpec]) -> Result<(), DeliveryError> {
        refuse()
    }
    fn answer_tap(&self, _token: &str, _note: &Outgoing) -> Result<(), DeliveryError> {
        refuse()
    }
    fn fetch_file(&self, _file: &FileRef, _max_bytes: u64) -> Result<Vec<u8>, DeliveryError> {
        refuse()
    }
    fn identity(&self) -> Result<String, DeliveryError> {
        refuse()
    }
    fn send_file(
        &self,
        _to: &SurfaceRef,
        _name: &Outgoing,
        _ext: &str,
        _bytes: &[u8],
        _caption: &Outgoing,
    ) -> Result<MessageRef, DeliveryError> {
        refuse()
    }
}

struct Clock<'a> {
    now: Arc<AtomicI64>,
    naps: RefCell<Vec<Duration>>,
    limit: usize,
    stop: &'a AtomicBool,
}

impl Rest for Clock<'_> {
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::Relaxed)
    }
    fn rest(&self, d: Duration) -> bool {
        self.naps.borrow_mut().push(d);
        self.now.fetch_add(i64::try_from(d.as_millis()).unwrap_or(0), Ordering::Relaxed);
        if self.naps.borrow().len() >= self.limit {
            self.stop.store(true, Ordering::Relaxed);
        }
        false
    }
}

pub(super) struct Run {
    pub calls: Vec<Call>,
    pub store: Store,
    pub logs: Vec<String>,
    pub naps: Vec<Duration>,
}

impl Run {
    /// The text, thread and "silent" flag of each message send, in order.
    pub fn sends(&self) -> Vec<(String, i64, bool)> {
        self.calls.iter().filter(|c| c.name == "send").map(|c| (c.text.clone(), c.thread, !c.alert)).collect()
    }
    pub fn methods(&self) -> Vec<&'static str> {
        self.calls.iter().map(|c| c.name).collect()
    }
    pub fn times(&self, method: &str) -> Vec<i64> {
        self.calls.iter().filter(|c| c.name == method).map(|c| c.at_ms).collect()
    }
    pub fn creates(&self) -> usize {
        self.methods().iter().filter(|m| **m == "open_surface").count()
    }
    pub fn queued(&self) -> usize {
        self.store.rows.borrow().iter().filter(|q| !q.sent).count()
    }
}

pub(super) fn row(id: i64, task: &str, group: i64, text: &str) -> OutRow {
    OutRow {
        id,
        task_id: task.to_owned(),
        place: None,
        step: 0,
        group_id: group,
        kind: RowKind::Message,
        text: text.to_owned(),
        alert: false,
        attempts: 0,
        created_at_ms: 0,
    }
}

pub(super) fn surface_row(id: i64, task: &str, phase: Phase, title: &str) -> OutRow {
    OutRow { kind: RowKind::Surface(phase), ..row(id, task, id, title) }
}

pub(super) struct Setup {
    pub rows: Vec<OutRow>,
    pub script: Vec<Scripted>,
    pub surfaces: Vec<(&'static str, i64)>,
    pub start_ms: i64,
    /// The title the store knows for a task that has no surface.
    pub title: &'static str,
    /// `recreate_ok_at` of the preset surfaces.
    pub ok_at: i64,
    /// Whether the preset surfaces are closed.
    pub closed: bool,
    /// The stored title of the preset surfaces.
    pub surface_title: &'static str,
    pub fail_saves: bool,
    pub naps: usize,
    pub mark_failures: u32,
    pub read_failures: u32,
    pub stopped: bool,
    pub max_text: usize,
    pub max_title: usize,
    pub cards: Vec<(i64, CardSend)>,
}

pub(super) fn setup(rows: Vec<OutRow>) -> Setup {
    Setup {
        rows,
        script: Vec::new(),
        surfaces: Vec::new(),
        start_ms: 1000,
        title: "T",
        ok_at: 0,
        closed: false,
        surface_title: "T",
        fail_saves: false,
        naps: 40,
        mark_failures: 0,
        read_failures: 0,
        stopped: false,
        max_text: 4096,
        max_title: 128,
        cards: Vec::new(),
    }
}

fn limits(max_text: usize, max_title: usize) -> Limits {
    Limits {
        max_text,
        max_title,
        max_caption: 1024,
        max_file_bytes: 1024,
        max_action_id: 64,
        min_send_gap_ms: 0,
        typing: false,
        state_icon: false,
        command_menu: false,
        edit: false,
        files_in: false,
        files_out: false,
    }
}

pub(super) fn drive(s: Setup) -> Run {
    let now = Arc::new(AtomicI64::new(s.start_ms));
    let chan = FakeChannel {
        now: Arc::clone(&now),
        script: Mutex::new(s.script.into_iter().collect()),
        calls: Mutex::default(),
        threads: AtomicI64::new(100),
        limits: limits(s.max_text, s.max_title),
    };
    let store = Store::default();
    store.mark_failures.set(s.mark_failures);
    store.read_failures.set(s.read_failures);
    store.fail_saves.set(s.fail_saves);
    store.cards.borrow_mut().extend(s.cards);
    for r in s.rows {
        store.titles.borrow_mut().push((r.task_id.clone(), s.title.to_owned()));
        store.rows.borrow_mut().push(Queued { row: r, next_try: 0, sent: false });
    }
    for (task, thread) in s.surfaces {
        let row = SurfaceRow {
            surface: at(thread),
            title: s.surface_title.to_owned(),
            closed: s.closed,
            created_at: 0,
            recreate_ok_at: s.ok_at,
        };
        store.surfaces.borrow_mut().push((task.to_owned(), row));
    }
    let stop = AtomicBool::new(s.stopped);
    let clock = Clock { now, naps: RefCell::default(), limit: s.naps, stop: &stop };
    let logs = RefCell::new(Vec::new());
    let log = |l: &str| logs.borrow_mut().push(l.to_owned());
    let lp = SendLoop {
        channel: &chan,
        outbox: &store,
        surfaces: &store,
        rest: &clock,
        log: &log,
        stop: &stop,
        replaced_notice: NOTICE,
        backoff_base: Duration::from_secs(1),
        state: LoopState::default(),
    };
    lp.run();
    let naps = clock.naps.borrow().clone();
    let calls = chan.calls.lock().unwrap().clone();
    Run { calls, store, logs: logs.into_inner(), naps }
}

/// The text the tests pass as the replacement notice.
pub(super) const NOTICE: &str = "The old surface was gone. This one replaces it.";

pub(super) fn server_error() -> Scripted {
    ("send", Err(DeliveryError::Down("Bot API code 500".to_owned())))
}

pub(super) fn gone() -> Scripted {
    ("send", Err(DeliveryError::Gone))
}
