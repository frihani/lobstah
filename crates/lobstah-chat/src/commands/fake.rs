//! The strict fake of the command tests. It is the `Flows` and the `Cases` of one channel, and it records every call in order.
//! A place answers from a queue of lookups: an extra lookup fails the test, and so does an unused one. A seam the commands must not call panics.
//! Defaults equal the real ones: a change reports `Ok(true)`, a failed queued count is 0.

use std::cell::RefCell;
use std::collections::VecDeque;

use lobstah_core::channel::ids::{ActionId, AreaId, ChannelName, ThreadId};
use lobstah_core::channel::surface::{MessageRef, SurfaceRef};
use lobstah_core::channel::{Name, Outgoing};
use lobstah_core::ids::{ClaudeSessionId, SessionName, TaskId};
use lobstah_core::state::{Recovery, Runtime, Turn};
use lobstah_core::task::Lifecycle;
use lobstah_tasks::{AppError, EscOutcome, TaskRecord};

use super::*;

pub(super) const WORDS: Words = Words {
    task_only: "TASK_ONLY",
    top_only: "TOP_ONLY",
    help: "HELP",
    no_task: "NO_TASK",
    lookup_failed: "the lookup failed",
};
pub(super) const SECRET: &str = "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6";

#[derive(Clone, Copy)]
pub(super) enum Look {
    Task,
    Nobody,
    Fail,
}

pub(super) fn record(n: u8, title: &str) -> TaskRecord {
    let id = TaskId::from_bytes([n; 16]);
    TaskRecord {
        short_id: id.short_id(),
        tmux_session: SessionName::parse(&format!("lb-{}", id.short_id())).unwrap(),
        id,
        title: title.to_owned(),
        slug: "s".to_owned(),
        origin: "desktop".to_owned(),
        cwd: "/w".to_owned(),
        lifecycle: Lifecycle::Open,
        runtime: Runtime::Starting,
        turn: Turn::New,
        runtime_id: None,
        claude_session_id: ClaudeSessionId::parse("00000000-0000-4000-8000-000000000011").unwrap(),
        created_at: "a".to_owned(),
        updated_at: "a".to_owned(),
        completed_at: None,
        recovery: Recovery::InterruptedWork,
        claude_started: false,
        launch_args: Vec::new(),
    }
}

pub(super) fn at() -> SurfaceRef {
    SurfaceRef {
        channel: ChannelName::from_static("fake"),
        area: AreaId::from_number(1),
        thread: ThreadId::parse("7").unwrap(),
    }
}

pub(super) struct Fake {
    pub(super) top: bool,
    pub(super) looks: RefCell<VecDeque<Look>>,
    pub(super) calls: RefCell<Vec<String>>,
    pub(super) open: Result<Vec<TaskRecord>, AppError>,
    pub(super) task: TaskRecord,
    pub(super) queued: usize,
    pub(super) changed: Result<bool, AppError>,
    pub(super) esc: Result<EscOutcome, AppError>,
    pub(super) rename: Result<(), AppError>,
    pub(super) star: Result<(), AppError>,
    pub(super) get_fails: Option<AppError>,
}

impl Fake {
    pub(super) fn new(top: bool, looks: &[Look]) -> Self {
        let task = record(1, "t");
        Self {
            top,
            looks: RefCell::new(looks.iter().copied().collect()),
            calls: RefCell::new(Vec::new()),
            open: Ok(vec![task.clone()]),
            esc: Ok(EscOutcome::Interrupted(task.clone())),
            task,
            queued: 0,
            changed: Ok(true),
            rename: Ok(()),
            star: Ok(()),
            get_fails: None,
        }
    }

    pub(super) fn note(&self, line: String) {
        self.calls.borrow_mut().push(line);
    }

    pub(super) fn run(&self, name: Name, args: &str) -> Vec<String> {
        let log = RefCell::new(Vec::new());
        let sink = |l: &str| log.borrow_mut().push(l.to_owned());
        let dispatch = Dispatch { label: "fake", words: &WORDS, flows: self, cases: self, log: &sink };
        dispatch.run(&at(), name, args);
        assert!(self.looks.borrow().is_empty(), "scripted lookups left unused: {:?}", self.looks.borrow().len());
        let mut calls = self.calls.borrow().clone(); // no-mut: the log lines are appended
        calls.extend(log.borrow().iter().map(|l| format!("log:{l}")));
        calls
    }
}

impl Flows for Fake {
    fn top_level(&self, _: &SurfaceRef) -> bool {
        self.note("top_level".to_owned());
        self.top
    }
    fn task_at(&self, _: &SurfaceRef) -> Result<Option<String>, LookupFailed> {
        self.note("task_at".to_owned());
        match self.looks.borrow_mut().pop_front().unwrap() {
            Look::Task => Ok(Some("t1".to_owned())),
            Look::Nobody => Ok(None),
            Look::Fail => Err(LookupFailed),
        }
    }
    fn bot_name(&self, _: &str) -> Option<String> {
        panic!("bot_name");
    }
    fn reply(&self, _: &SurfaceRef, line: &str) {
        self.note(format!("reply:{line}"));
    }
    fn send_text(&self, _: &str, _: &str, _: &SurfaceRef) {
        panic!("send_text");
    }
    fn start_task(&self, text: &str, adopt: Option<&SurfaceRef>) {
        self.note(format!("start_task:{text}:{}", adopt.is_some()));
    }
    fn run_command(&self, _: &SurfaceRef, _: Name, _: &str) {
        panic!("run_command");
    }
    fn tap(&self, _: &SurfaceRef, _: &MessageRef, _: Option<&ActionId>, _: &str) {
        panic!("tap");
    }
}

impl Cases for Fake {
    fn list_open(&self) -> Result<Vec<TaskRecord>, AppError> {
        self.note("list_open".to_owned());
        self.open.clone()
    }
    fn queued(&self, _: &TaskRecord) -> usize {
        self.note("queued".to_owned());
        self.queued
    }
    fn get(&self, id: &str) -> Result<TaskRecord, AppError> {
        self.note(format!("get:{id}"));
        self.get_fails.clone().map_or_else(|| Ok(self.task.clone()), Err)
    }
    fn complete(&self, id: &str) -> Result<bool, AppError> {
        self.note(format!("complete:{id}"));
        self.changed.clone()
    }
    fn archive(&self, id: &str) -> Result<bool, AppError> {
        self.note(format!("archive:{id}"));
        self.changed.clone()
    }
    fn reopen_task(&self, id: &str) -> Result<bool, AppError> {
        self.note(format!("reopen_task:{id}"));
        self.changed.clone()
    }
    fn stop(&self, id: &str) -> Result<bool, AppError> {
        self.note(format!("stop:{id}"));
        self.changed.clone()
    }
    fn esc(&self, id: &str) -> Result<EscOutcome, AppError> {
        self.note(format!("esc:{id}"));
        self.esc.clone()
    }
    fn rename(&self, id: &str, title: &str) -> Result<(), AppError> {
        self.note(format!("rename:{id}:{title}"));
        self.rename.clone()
    }
    fn set_starred(&self, id: &str, on: bool) -> Result<(), AppError> {
        self.note(format!("set_starred:{id}:{on}"));
        self.star.clone()
    }
    fn restart_task(&self, id: &str) -> Result<bool, AppError> {
        self.note(format!("restart_task:{id}"));
        self.changed.clone()
    }
    fn offer_run(&self, _: &SurfaceRef, id: &str) {
        self.note(format!("offer_run:{id}"));
    }
    fn offer_recover(&self, _: &SurfaceRef, id: &str) {
        self.note(format!("offer_recover:{id}"));
    }
    fn list_recover(&self, _: &SurfaceRef) {
        self.note("list_recover".to_owned());
    }
    fn reply_out(&self, _: &SurfaceRef, text: &Outgoing) {
        self.note(format!("reply_out:{}", text.as_str()));
    }
}

pub(super) fn seq(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

pub(super) fn with(head: &[&str], tail: &[String]) -> Vec<String> {
    head.iter().map(|s| (*s).to_owned()).chain(tail.iter().cloned()).collect()
}

pub(super) fn status_reply() -> String {
    let t = record(1, "t");
    format!("reply:State {}. Turn {}. Runtime {}. Queued 0.", t.lifecycle.as_str(), t.turn.as_str(), t.runtime.as_str())
}

pub(super) fn list_reply() -> String {
    let t = record(1, "t");
    format!("reply_out:{} {} {} queued 0 t", t.short_id, t.runtime.as_str(), t.turn.as_str())
}
