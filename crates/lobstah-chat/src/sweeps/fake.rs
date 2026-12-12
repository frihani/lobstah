//! A strict fake channel for the sweep tests. Every call is recorded in order. An unexpected call fails the test.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::ids::{AreaId, ChannelName, ThreadId};
use lobstah_core::channel::{Outgoing, Title};
use lobstah_delivery::{
    Channel, CommandSpec, DeliveryError, FileRef, IconSet, Limits, MessageRef, Outbound, SurfaceRef, Urgency,
};

pub(super) type Log = Arc<Mutex<Vec<String>>>;

pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) const NAME: ChannelName = ChannelName::from_static("fake");

const LIMITS: Limits = Limits {
    max_text: 4096,
    max_title: 128,
    max_caption: 1024,
    max_file_bytes: 1_000_000,
    max_action_id: 64,
    min_send_gap_ms: 0,
    typing: true,
    state_icon: true,
    command_menu: true,
    edit: false,
    files_in: false,
    files_out: false,
};

/// The place of topic `n`.
pub(super) fn at(n: i64) -> SurfaceRef {
    SurfaceRef { channel: NAME, area: AreaId::from_number(1), thread: ThreadId::from_number(n) }
}

/// The scripted results are taken in order. An empty script gives the real default: success.
pub(super) struct Fake {
    pub log: Log,
    pub typing: Mutex<VecDeque<Result<(), DeliveryError>>>,
    pub icon: Mutex<VecDeque<Result<IconSet, DeliveryError>>>,
    pub menu: Mutex<VecDeque<Result<(), DeliveryError>>>,
    /// Runs inside each call. False means the sweep holds a lock across the call.
    pub probe: OnceLock<Box<dyn Fn() -> bool + Send + Sync>>,
}

impl Fake {
    pub fn new(log: &Log) -> Arc<Self> {
        Arc::new(Self {
            log: Arc::clone(log),
            typing: Mutex::new(VecDeque::new()),
            icon: Mutex::new(VecDeque::new()),
            menu: Mutex::new(VecDeque::new()),
            probe: OnceLock::new(),
        })
    }

    fn call(&self, line: String) {
        assert!(self.probe.get().is_none_or(|p| p()), "a lock is held across a channel call");
        lock(&self.log).push(line);
    }
}

fn unexpected<T>(what: &str) -> T {
    panic!("unexpected channel call: {what}")
}

impl Channel for Fake {
    fn name(&self) -> ChannelName {
        NAME
    }
    fn limits(&self) -> &Limits {
        &LIMITS
    }
    fn open_surface(&self, _: &Title, _: Icon) -> Result<SurfaceRef, DeliveryError> {
        unexpected("open_surface")
    }
    fn send(&self, _: &SurfaceRef, _: &Outbound) -> Result<MessageRef, DeliveryError> {
        unexpected("send")
    }
    fn edit(&self, _: &MessageRef, _: &Outbound) -> Result<(), DeliveryError> {
        unexpected("edit")
    }
    fn clear_buttons(&self, _: &MessageRef, _: Urgency) -> Result<(), DeliveryError> {
        unexpected("clear_buttons")
    }
    fn set_state(&self, _: &SurfaceRef, _: &Title, _: Icon) -> Result<(), DeliveryError> {
        unexpected("set_state")
    }
    fn retitle(&self, _: &SurfaceRef, _: &Title) -> Result<(), DeliveryError> {
        unexpected("retitle")
    }
    fn close(&self, _: &SurfaceRef) -> Result<(), DeliveryError> {
        unexpected("close")
    }
    fn reopen(&self, _: &SurfaceRef) -> Result<(), DeliveryError> {
        unexpected("reopen")
    }
    fn set_icon(&self, s: &SurfaceRef, icon: Icon) -> Result<IconSet, DeliveryError> {
        self.call(format!("set_icon {} {icon:?}", s.thread.as_str()));
        lock(&self.icon).pop_front().unwrap_or(Ok(IconSet::Set))
    }
    fn typing(&self, s: &SurfaceRef) -> Result<(), DeliveryError> {
        self.call(format!("typing {}", s.thread.as_str()));
        lock(&self.typing).pop_front().unwrap_or(Ok(()))
    }
    fn sync_commands(&self, commands: &[CommandSpec]) -> Result<(), DeliveryError> {
        self.call(format!("sync_commands {}", commands.len()));
        lock(&self.menu).pop_front().unwrap_or(Ok(()))
    }
    fn answer_tap(&self, _: &str, _: &Outgoing) -> Result<(), DeliveryError> {
        unexpected("answer_tap")
    }
    fn fetch_file(&self, _: &FileRef, _: u64) -> Result<Vec<u8>, DeliveryError> {
        unexpected("fetch_file")
    }
    fn identity(&self) -> Result<String, DeliveryError> {
        unexpected("identity")
    }
    fn send_file(
        &self,
        _: &SurfaceRef,
        _: &Outgoing,
        _: &str,
        _: &[u8],
        _: &Outgoing,
    ) -> Result<MessageRef, DeliveryError> {
        unexpected("send_file")
    }
}
