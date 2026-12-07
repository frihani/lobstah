//! The send loop over fakes: no network, no real time. The clock moves only when the loop rests.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use lobstah_core::telegram::Phase;
use serde_json::{Value, json};

use crate::client::{BotClient, BotTransport};
use crate::envelope::Envelope;
use crate::error::TelegramError;
use crate::outbox::*;

type Reply = Result<Envelope, TelegramError>;

fn env_ok(result: &Value) -> Envelope {
    Envelope { ok: true, result: Some(result.clone()), error_code: None, description: None, retry_after: None }
}

fn env_err(code: i64, description: &str, retry_after: Option<u64>) -> Envelope {
    let (error_code, description) = (Some(code), Some(description.to_owned()));
    Envelope { ok: false, result: None, error_code, description, retry_after }
}

struct Fake {
    now: Rc<Cell<i64>>,
    script: RefCell<VecDeque<(&'static str, Reply)>>,
    calls: RefCell<Vec<(String, Value, i64)>>,
    threads: Cell<i64>,
}

impl BotTransport for Rc<Fake> {
    fn call(&self, method: &str, body: &Value, _t: Duration) -> Reply {
        self.calls.borrow_mut().push((method.to_owned(), body.clone(), self.now.get()));
        let at = self.script.borrow().iter().position(|(m, _)| *m == method);
        if let Some((_, r)) = at.and_then(|i| self.script.borrow_mut().remove(i)) {
            return r;
        }
        match method {
            "createForumTopic" => {
                self.threads.set(self.threads.get() + 1);
                Ok(env_ok(&json!({"message_thread_id": self.threads.get()})))
            }
            "sendMessage" => Ok(env_ok(&json!({"message_id": 1}))),
            _ => Ok(env_ok(&json!(true))),
        }
    }
}

struct QRow {
    row: OutboxRow,
    next_try: i64,
    sent: bool,
}

#[derive(Default)]
struct Store {
    rows: RefCell<Vec<QRow>>,
    topics: RefCell<Vec<(String, Topic)>>,
    titles: RefCell<Vec<(String, String)>>,
    mark_failures: Cell<u32>,
    /// Every `save_topic` fails while it is set.
    fail_saves: Cell<bool>,
}

impl OutboxStore for Store {
    fn heads_due(&self, now: i64) -> Result<Vec<OutboxRow>, StoreFault> {
        let rows = self.rows.borrow();
        let queued: Vec<&QRow> = rows.iter().filter(|q| !q.sent).collect();
        let heads =
            queued.iter().filter(|q| !queued.iter().any(|o| o.row.task_id == q.row.task_id && o.row.id < q.row.id));
        Ok(heads.filter(|q| q.next_try <= now).map(|q| q.row.clone()).collect())
    }
    fn next_due(&self) -> Result<Option<i64>, StoreFault> {
        let due = self.heads_due(i64::MAX)?;
        let rows = self.rows.borrow();
        Ok(due.iter().filter_map(|d| rows.iter().find(|q| q.row.id == d.id).map(|q| q.next_try)).min())
    }
    fn mark_sent(&self, id: i64) -> Result<(), StoreFault> {
        if self.mark_failures.get() > 0 {
            self.mark_failures.set(self.mark_failures.get() - 1);
            return Err(StoreFault);
        }
        self.rows.borrow_mut().iter_mut().filter(|q| q.row.id == id).for_each(|q| q.sent = true);
        Ok(())
    }
    fn retry_later(&self, id: i64, attempts: u32, next: i64) -> Result<(), StoreFault> {
        for q in self.rows.borrow_mut().iter_mut().filter(|q| q.row.id == id) {
            q.row.attempts = attempts;
            q.next_try = next;
        }
        Ok(())
    }
    fn drop_row(&self, id: i64) -> Result<(), StoreFault> {
        self.rows.borrow_mut().retain(|q| q.row.id != id);
        Ok(())
    }
    fn drop_group(&self, task: &str, group: i64) -> Result<(), StoreFault> {
        self.rows.borrow_mut().retain(|q| !(q.row.task_id == task && q.row.group_id == group));
        Ok(())
    }
    fn set_step(&self, id: i64, step: u32) -> Result<(), StoreFault> {
        self.rows.borrow_mut().iter_mut().filter(|q| q.row.id == id).for_each(|q| q.row.step = step);
        Ok(())
    }
}

impl TopicStore for Store {
    fn topic(&self, task: &str) -> Result<Option<Topic>, StoreFault> {
        Ok(self.topics.borrow().iter().find(|(t, _)| t == task).map(|(_, t)| t.clone()))
    }
    fn save_topic(&self, task: &str, topic: &Topic) -> Result<(), StoreFault> {
        if self.fail_saves.get() {
            return Err(StoreFault);
        }
        self.topics.borrow_mut().retain(|(t, _)| t != task);
        self.topics.borrow_mut().push((task.to_owned(), topic.clone()));
        Ok(())
    }
    fn forget_topic(&self, task: &str) -> Result<(), StoreFault> {
        self.topics.borrow_mut().retain(|(t, _)| t != task);
        Ok(())
    }
    fn set_title(&self, task: &str, title: &str) -> Result<(), StoreFault> {
        self.topics
            .borrow_mut()
            .iter_mut()
            .filter(|(t, _)| t == task)
            .for_each(|(_, t)| title.clone_into(&mut t.title));
        Ok(())
    }
    fn set_closed(&self, task: &str, closed: bool) -> Result<(), StoreFault> {
        self.topics.borrow_mut().iter_mut().filter(|(t, _)| t == task).for_each(|(_, t)| t.closed = closed);
        Ok(())
    }
    fn set_recreate_ok_at(&self, task: &str, at_ms: i64) -> Result<(), StoreFault> {
        self.topics.borrow_mut().iter_mut().filter(|(t, _)| t == task).for_each(|(_, t)| t.recreate_ok_at_ms = at_ms);
        Ok(())
    }
    fn task_title(&self, task: &str) -> Result<Option<(String, Phase)>, StoreFault> {
        Ok(self.titles.borrow().iter().find(|(t, _)| t == task).map(|(_, n)| (n.clone(), Phase::Active)))
    }
}

struct Clock<'a> {
    now: Rc<Cell<i64>>,
    naps: RefCell<Vec<Duration>>,
    limit: usize,
    stop: &'a AtomicBool,
}

impl Rest for Clock<'_> {
    fn now_ms(&self) -> i64 {
        self.now.get()
    }
    fn rest(&self, d: Duration) -> bool {
        self.naps.borrow_mut().push(d);
        self.now.set(self.now.get() + i64::try_from(d.as_millis()).unwrap_or(0));
        if self.naps.borrow().len() >= self.limit {
            self.stop.store(true, Ordering::Relaxed);
        }
        false
    }
}

struct Run {
    fake: Rc<Fake>,
    store: Store,
    logs: Vec<String>,
    naps: Vec<Duration>,
}

impl Run {
    fn sends(&self) -> Vec<(String, i64, bool)> {
        let sent = self.fake.calls.borrow().iter().filter(|(m, _, _)| m == "sendMessage").cloned().collect::<Vec<_>>();
        sent.iter()
            .map(|(_, b, _)| {
                (
                    b["text"].as_str().unwrap().to_owned(),
                    b["message_thread_id"].as_i64().unwrap(),
                    b["disable_notification"] == true,
                )
            })
            .collect()
    }
    fn methods(&self) -> Vec<String> {
        self.fake.calls.borrow().iter().map(|(m, _, _)| m.clone()).collect()
    }
    fn times(&self, method: &str) -> Vec<i64> {
        self.fake.calls.borrow().iter().filter(|(m, _, _)| m == method).map(|(_, _, t)| *t).collect()
    }
    fn queued(&self) -> usize {
        self.store.rows.borrow().iter().filter(|q| !q.sent).count()
    }
}

fn row(id: i64, task: &str, group: i64, text: &str) -> OutboxRow {
    OutboxRow {
        id,
        task_id: task.to_owned(),
        chat_id: 0,
        thread_id: 0,
        step: 0,
        group_id: group,
        kind: RowKind::Message,
        text: text.to_owned(),
        alert: false,
        attempts: 0,
        created_at_ms: 0,
    }
}

fn topic_row(id: i64, task: &str, phase: Phase, title: &str) -> OutboxRow {
    OutboxRow { kind: RowKind::Topic(phase), ..row(id, task, id, title) }
}

struct Setup {
    rows: Vec<OutboxRow>,
    script: Vec<(&'static str, Reply)>,
    topics: Vec<(&'static str, i64)>,
    start_ms: i64,
    /// The title the store knows for a task that has no topic.
    title: &'static str,
    /// `recreate_ok_at_ms` of the preset topics.
    ok_at: i64,
    /// Whether the preset topics are closed.
    closed: bool,
    /// The stored title of the preset topics.
    topic_title: &'static str,
    fail_saves: bool,
    naps: usize,
    mark_failures: u32,
    stopped: bool,
}

fn setup(rows: Vec<OutboxRow>) -> Setup {
    Setup {
        rows,
        script: Vec::new(),
        topics: Vec::new(),
        start_ms: 1000,
        title: "T",
        ok_at: 0,
        closed: false,
        topic_title: "T",
        fail_saves: false,
        naps: 40,
        mark_failures: 0,
        stopped: false,
    }
}

fn drive(s: Setup) -> Run {
    let now = Rc::new(Cell::new(s.start_ms));
    let fake = Rc::new(Fake {
        now: Rc::clone(&now),
        script: RefCell::new(s.script.into_iter().collect()),
        calls: RefCell::default(),
        threads: Cell::new(100),
    });
    let store = Store::default();
    store.mark_failures.set(s.mark_failures);
    store.fail_saves.set(s.fail_saves);
    for r in s.rows {
        store.titles.borrow_mut().push((r.task_id.clone(), s.title.to_owned()));
        store.rows.borrow_mut().push(QRow { row: r, next_try: 0, sent: false });
    }
    for (task, thread_id) in s.topics {
        store.topics.borrow_mut().push((
            task.to_owned(),
            Topic {
                thread_id,
                title: s.topic_title.to_owned(),
                closed: s.closed,
                created_at_ms: 0,
                recreate_ok_at_ms: s.ok_at,
            },
        ));
    }
    let stop = AtomicBool::new(s.stopped);
    let clock = Clock { now, naps: RefCell::default(), limit: s.naps, stop: &stop };
    let logs = RefCell::new(Vec::new());
    let log = |l: &str| logs.borrow_mut().push(l.to_owned());
    let client = BotClient::new(Rc::clone(&fake));
    let lp = SendLoop {
        client: &client,
        outbox: &store,
        topics: &store,
        rest: &clock,
        log: &log,
        stop: &stop,
        chat_id: 22,
        backoff_base: Duration::from_secs(1),
        state: LoopState::default(),
    };
    lp.run();
    let naps = clock.naps.borrow().clone();
    Run { fake, store, logs: logs.into_inner(), naps }
}

fn server_error() -> Envelope {
    env_err(500, "Internal Server Error", None)
}

mod gone;
mod more;
mod storm;

#[test]
fn rows_go_in_id_order_per_task_and_a_failing_task_does_not_block_another() {
    let s = Setup {
        script: vec![("sendMessage", Ok(server_error()))],
        ..setup(vec![row(1, "A", 1, "a1"), row(2, "A", 2, "a2"), row(3, "B", 3, "b1")])
    };
    let r = drive(s);
    let texts: Vec<String> = r.sends().into_iter().map(|(t, _, _)| t).collect();
    assert_eq!(texts, ["a1", "b1", "a1", "a2"]);
    assert_eq!(r.queued(), 0);
}

#[test]
fn a_task_with_no_topic_gets_one_named_from_its_title() {
    let create = ("createForumTopic", Ok(env_ok(&json!({"message_thread_id": 9}))));
    let r = drive(Setup { script: vec![create], ..setup(vec![row(1, "A", 1, "hello")]) });
    assert_eq!(r.methods()[..2], ["createForumTopic", "sendMessage"]);
    assert_eq!(r.sends()[0].1, 9);
    assert_eq!(r.store.topic("A").unwrap().unwrap().title, "T");
}

#[test]
fn a_task_with_no_topic_gets_one_named_from_its_redacted_title() {
    let s = Setup { title: "fix Bearer abcdef0123456789abcdef", ..setup(vec![row(1, "A", 1, "hello")]) };
    let r = drive(s);
    let body = r.fake.calls.borrow()[0].1.to_string();
    assert!(!body.contains("abcdef0123") && body.contains("redacted"), "{body}");
    assert!(!r.store.topic("A").unwrap().unwrap().title.contains("abcdef0123"));
}

#[test]
fn backoff_doubles_from_one_second_to_sixty_and_naps_stay_within_200_ms() {
    let s = Setup {
        script: (0..8).map(|_| ("sendMessage", Ok(server_error()))).collect(),
        topics: vec![("A", 5)],
        naps: 3000,
        ..setup(vec![row(1, "A", 1, "x")])
    };
    let r = drive(s);
    let t = r.times("sendMessage");
    let gaps: Vec<i64> = t.windows(2).map(|w| w[1] - w[0]).collect();
    assert_eq!(gaps, [1000, 2000, 4000, 8000, 16000, 32000, 60000, 60000]);
    assert!(r.naps.iter().all(|n| *n <= Duration::from_millis(200)));
}

#[test]
fn retry_after_is_honored_and_capped_at_one_hour() {
    for (asked, want) in [(300_u64, 300_000_i64), (99_999, 3_600_000), (0, 1000)] {
        let s = Setup {
            script: vec![("sendMessage", Ok(env_err(429, "Too Many Requests", Some(asked))))],
            topics: vec![("A", 5)],
            naps: 30_000,
            ..setup(vec![row(1, "A", 1, "x")])
        };
        let t = drive(s).times("sendMessage");
        assert_eq!(t[1] - t[0], want, "{asked}");
    }
}
