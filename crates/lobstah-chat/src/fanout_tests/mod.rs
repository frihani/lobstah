//! `Fanout` against a fake store that records each call and can be told to fail.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use lobstah_core::channel::ids::{AreaId, ChannelName, ThreadId};
use lobstah_core::channel::{Outgoing, Phase};
use lobstah_core::ids::TaskId;
use lobstah_delivery::{Limits, SurfaceRef};
use lobstah_tasks::{AppError, Enqueued, NewRows, Notifier, Opened, Outcome};

use crate::fanout::{Cards, ERROR_ALERT, FanChannel, FanStore, Fanout, Finished, Reminders};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Enq { channel: String, task: String, kind: String, chunks: Vec<String>, key: Option<String>, alert: bool, now: i64 },
    Farewell { channel: String, task: String, title: String, now: i64 },
    Adopt { task: String, at: SurfaceRef, now: i64 },
    Cancel { channel: String, task: String, now: i64 },
}

#[derive(Default)]
struct Fake {
    calls: Mutex<Vec<Call>>,
    fail: AtomicBool,
    surface: AtomicBool,
    dropped: Mutex<Vec<i64>>,
    adopt_ok: AtomicBool,
    farewell_ok: AtomicBool,
}

impl Fake {
    fn calls(&self) -> Vec<Call> {
        self.calls.lock().map(|c| c.clone()).unwrap_or_default()
    }
    fn push(&self, c: Call) {
        // no-mut: the lock guard is written through
        if let Ok(mut v) = self.calls.lock() {
            v.push(c);
        }
    }
    fn res<T>(&self, ok: T) -> Result<T, AppError> {
        if self.fail.load(Ordering::SeqCst) { Err(AppError::Storage) } else { Ok(ok) }
    }
}

impl FanStore for Fake {
    fn enqueue(&self, channel: &ChannelName, task: &str, rows: &NewRows<'_>, now: i64) -> Result<Enqueued, AppError> {
        self.push(Call::Enq {
            channel: channel.as_str().to_owned(),
            task: task.to_owned(),
            kind: rows.kind.to_owned(),
            chunks: rows.chunks.iter().map(|c| c.as_str().to_owned()).collect(),
            key: rows.key.map(str::to_owned),
            alert: rows.alert,
            now,
        });
        let dropped = self.dropped.lock().map(|d| d.clone()).unwrap_or_default();
        self.res(Enqueued { ids: vec![1], dropped })
    }
    fn farewell(&self, channel: &ChannelName, task: &str, title: &Outgoing, now: i64) -> Result<bool, AppError> {
        let (channel, task, title) = (channel.as_str().to_owned(), task.to_owned(), title.as_str().to_owned());
        self.push(Call::Farewell { channel, task, title, now });
        self.res(self.farewell_ok.load(Ordering::SeqCst))
    }
    fn has_surface(&self, _: &ChannelName, _: &str) -> bool {
        self.surface.load(Ordering::SeqCst)
    }
    fn adopt(&self, task: &str, at: &SurfaceRef, now: i64) -> Result<bool, AppError> {
        self.push(Call::Adopt { task: task.to_owned(), at: at.clone(), now });
        self.res(self.adopt_ok.load(Ordering::SeqCst))
    }
    fn cancel_task(&self, channel: &ChannelName, task: &str, now: i64) -> Result<usize, AppError> {
        self.push(Call::Cancel { channel: channel.as_str().to_owned(), task: task.to_owned(), now });
        self.res(1)
    }
}

#[derive(Default)]
struct Marks {
    marked: Mutex<Vec<String>>,
    mark_ok: AtomicBool,
    found: Mutex<Option<Vec<Finished>>>,
}

impl Reminders for Marks {
    fn mark_stuck(&self, reminder: &str) -> bool {
        // no-mut: the lock guard is written through
        if let Ok(mut m) = self.marked.lock() {
            m.push(reminder.to_owned());
        }
        self.mark_ok.load(Ordering::SeqCst)
    }
    fn finished_open(&self) -> Option<Vec<Finished>> {
        self.found.lock().ok().and_then(|f| f.clone())
    }
}

struct Rig {
    fan: Fanout,
    stores: Vec<Arc<Fake>>,
    marks: Arc<Marks>,
    log: Arc<Mutex<Vec<String>>>,
    wakes: Arc<AtomicUsize>,
}

impl Rig {
    fn log(&self) -> Vec<String> {
        self.log.lock().map(|l| l.clone()).unwrap_or_default()
    }
}

fn limits() -> Limits {
    Limits {
        max_text: 10,
        max_title: 100,
        max_caption: 100,
        max_file_bytes: 1,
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

fn rig_with(names: &[&'static str], cards: Option<Arc<dyn Cards>>) -> Rig {
    let log = Arc::new(Mutex::new(Vec::new()));
    let wakes = Arc::new(AtomicUsize::new(0));
    let marks = Arc::new(Marks { mark_ok: AtomicBool::new(true), ..Marks::default() });
    let stores: Vec<Arc<Fake>> = names
        .iter()
        .map(|_| {
            Arc::new(Fake { adopt_ok: AtomicBool::new(true), farewell_ok: AtomicBool::new(true), ..Fake::default() })
        })
        .collect();
    let mut cards = cards; // no-mut: the first channel takes the cards
    let channels = names
        .iter()
        .zip(&stores)
        .map(|(name, store)| {
            let (log, wakes) = (Arc::clone(&log), Arc::clone(&wakes));
            let channel = ChannelName::from_static(name);
            let at = channel.clone();
            FanChannel {
                name: channel,
                label: (*name).to_owned(),
                place_word: "spot".to_owned(),
                limits: limits(),
                store: Arc::clone(store) as Arc<dyn FanStore>,
                wake: Box::new(move || {
                    wakes.fetch_add(1, Ordering::SeqCst);
                }),
                log: Box::new(move |l| {
                    // no-mut: the lock guard is written through
                    if let Ok(mut v) = log.lock() {
                        v.push(l.to_owned());
                    }
                }),
                ack_text: "Delivered to Claude.".to_owned(),
                paste_failed: "failed".to_owned(),
                paste_lost: "lost".to_owned(),
                allow_text: true,
                close_after_s: 60,
                place: Some(Box::new(move |t| SurfaceRef {
                    channel: at.clone(),
                    area: AreaId::from_number(-5),
                    thread: ThreadId::from_number(t),
                })),
                cards: cards.take(),
            }
        })
        .collect();
    let fan = Fanout::new(channels, Arc::clone(&marks) as Arc<dyn Reminders>, || 42);
    Rig { fan, stores, marks, log, wakes }
}

fn rig(names: &[&'static str]) -> Rig {
    rig_with(names, None)
}

fn id() -> TaskId {
    TaskId::from_bytes([1; 16])
}

fn enq(channel: &str, kind: &str, chunks: &[&str], key: Option<&str>, alert: bool) -> Call {
    Call::Enq {
        channel: channel.to_owned(),
        task: id().as_str().to_owned(),
        kind: kind.to_owned(),
        chunks: chunks.iter().map(|c| (*c).to_owned()).collect(),
        key: key.map(str::to_owned),
        alert,
        now: 42,
    }
}

#[test]
fn surface_changed_queues_one_row_per_phase() {
    let r = rig(&["alpha"]);
    r.fan.surface_changed(&id(), "Title", Phase::Active);
    r.fan.surface_changed(&id(), "Title", Phase::Done);
    r.fan.surface_changed(&id(), "Title", Phase::Archived);
    let want = ["topic_active", "topic_done", "topic_archived"].map(|k| enq("alpha", k, &["Title"], None, false));
    assert_eq!(r.stores[0].calls(), want);
    assert_eq!(r.wakes.load(Ordering::SeqCst), 3);
}

#[test]
fn surface_changed_reaches_two_channels_in_order() {
    let r = rig(&["alpha", "beta"]);
    r.fan.surface_changed(&id(), "T", Phase::Done);
    assert_eq!(r.stores[0].calls(), [enq("alpha", "topic_done", &["T"], None, false)]);
    assert_eq!(r.stores[1].calls(), [enq("beta", "topic_done", &["T"], None, false)]);
}

#[test]
fn a_store_fault_on_one_channel_does_not_stop_the_next() {
    let r = rig(&["alpha", "beta"]);
    r.stores[0].fail.store(true, Ordering::SeqCst);
    r.fan.surface_changed(&id(), "T", Phase::Active);
    assert_eq!(r.stores[1].calls().len(), 1);
    assert_eq!(r.wakes.load(Ordering::SeqCst), 1);
    assert_eq!(r.log(), [format!("alpha: outbox write failed for task {}", id())]);
}

#[test]
fn one_channel_fault_logs_wakes_nothing_and_returns() {
    let r = rig(&["alpha"]);
    r.stores[0].fail.store(true, Ordering::SeqCst);
    r.fan.surface_changed(&id(), "T", Phase::Active);
    assert_eq!(r.wakes.load(Ordering::SeqCst), 0);
    assert_eq!(r.log().len(), 1);
}

#[test]
fn dropped_rows_are_logged_and_the_row_still_wakes() {
    let r = rig(&["alpha"]);
    // no-mut: the lock guard is written through
    if let Ok(mut d) = r.stores[0].dropped.lock() {
        d.push(7);
    }
    r.fan.surface_changed(&id(), "T", Phase::Active);
    assert_eq!(r.log(), [format!("alpha: outbox full for task {}, dropped rows [7]", id())]);
    assert_eq!(r.wakes.load(Ordering::SeqCst), 1);
}

#[test]
fn surface_adopted_binds_then_queues_the_title() {
    let r = rig(&["alpha"]);
    r.fan.surface_adopted(&id(), 9, "T", Phase::Active);
    let at = SurfaceRef {
        channel: ChannelName::from_static("alpha"),
        area: AreaId::from_number(-5),
        thread: ThreadId::from_number(9),
    };
    let want = [
        Call::Adopt { task: id().as_str().to_owned(), at, now: 42 },
        enq("alpha", "topic_active", &["T"], None, false),
    ];
    assert_eq!(r.stores[0].calls(), want);
    assert!(r.log().is_empty());
}

#[test]
fn a_refused_or_failed_bind_logs_and_still_queues_the_title() {
    let r = rig(&["alpha"]);
    r.stores[0].adopt_ok.store(false, Ordering::SeqCst);
    r.fan.surface_adopted(&id(), 9, "T", Phase::Active);
    assert_eq!(r.log(), [format!("alpha: thread 9 was not bound, task {} gets its own spot", id())]);
    r.stores[0].fail.store(true, Ordering::SeqCst);
    r.fan.surface_adopted(&id(), 9, "T", Phase::Active);
    assert_eq!(r.log()[1], format!("alpha: bind failed, task {} gets its own spot", id()));
    assert_eq!(r.stores[0].calls().len(), 4);
}

#[test]
fn surface_adopted_on_two_channels_binds_each_and_queues_each() {
    let r = rig(&["alpha", "beta"]);
    r.fan.surface_adopted(&id(), 3, "T", Phase::Done);
    for s in &r.stores {
        assert!(matches!(s.calls()[0], Call::Adopt { .. }));
        assert_eq!(s.calls().len(), 2);
    }
}

#[test]
fn task_deleted_queues_a_farewell_per_channel() {
    let r = rig(&["alpha", "beta"]);
    r.stores[1].farewell_ok.store(false, Ordering::SeqCst);
    r.fan.task_deleted(&id(), "T");
    let want =
        Call::Farewell { channel: "alpha".to_owned(), task: id().as_str().to_owned(), title: "T".to_owned(), now: 42 };
    assert_eq!(r.stores[0].calls(), [want]);
    assert_eq!(r.stores[1].calls().len(), 1);
    assert_eq!(r.wakes.load(Ordering::SeqCst), 1);
    r.stores[0].fail.store(true, Ordering::SeqCst);
    r.fan.task_deleted(&id(), "T");
    assert_eq!(r.log(), [format!("alpha: farewell write failed for task {}", id())]);
}

#[test]
fn input_delivered_splits_the_receipt_at_the_channel_limit() {
    let r = rig(&["alpha"]);
    r.fan.input_delivered(&id());
    assert_eq!(r.stores[0].calls(), [enq("alpha", "message", &["Delivered", "to Claude."], None, false)]);
}

#[test]
fn input_failed_says_failed_or_lost() {
    let r = rig(&["alpha", "beta"]);
    r.fan.input_failed(&id(), false);
    r.fan.input_failed(&id(), true);
    for (s, n) in r.stores.iter().zip(["alpha", "beta"]) {
        assert_eq!(s.calls(), [enq(n, "message", &["failed"], None, false), enq(n, "message", &["lost"], None, false)]);
    }
}

#[test]
fn reply_completed_queues_silent_ordered_chunks_under_one_key() {
    let r = rig(&["alpha", "beta"]);
    r.fan.reply_completed(&id(), "abcdefghijklmno", "k1");
    for (s, n) in r.stores.iter().zip(["alpha", "beta"]) {
        assert_eq!(s.calls(), [enq(n, "message", &["abcdefghij", "klmno"], Some("k1"), false)]);
    }
}

#[test]
fn reply_completed_redacts_and_skips_empty_text() {
    let r = rig(&["alpha"]);
    r.fan.reply_completed(&id(), "  \n ", "k");
    assert!(r.stores[0].calls().is_empty());
    let text = "key AKIAABCDEFGH12345678 and Authorization: Bearer abcdefghijklmnop1234567890";
    r.fan.reply_completed(&id(), text, "k2");
    let all = format!("{:?}", r.stores[0].calls());
    assert!(!all.contains("AKIAABCDEFGH12345678"), "{all}");
    assert!(!all.contains("abcdefghijklmnop1234567890"), "{all}");
}

#[test]
fn turn_failed_queues_the_fixed_alert_under_the_key() {
    let r = rig(&["alpha"]);
    r.fan.turn_failed(&id(), "e1");
    let shown = Outgoing::new(ERROR_ALERT);
    assert_eq!(r.stores[0].calls(), [enq("alpha", "message", &[shown.as_str()], Some("e1"), true)]);
}

#[test]
fn turn_ended_cancels_per_channel_and_logs_a_fault() {
    let r = rig(&["alpha", "beta"]);
    r.stores[0].fail.store(true, Ordering::SeqCst);
    r.fan.turn_ended(&id());
    let want = Call::Cancel { channel: "beta".to_owned(), task: id().as_str().to_owned(), now: 42 };
    assert_eq!(r.stores[1].calls(), [want]);
    assert_eq!(r.log(), ["alpha: interactions not cancelled"]);
}

mod more;
