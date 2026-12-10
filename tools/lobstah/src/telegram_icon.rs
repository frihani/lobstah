//! The topic icon sweep. It runs inside the send thread's rest steps, so there is no timer thread.
//! A pass reads the topics and their task state. A topic whose stored icon already matches costs no call.
//! No lock is held on a call. A closed topic is never edited. A failure never logs a text.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::typing::quiet_until;
use lobstah_database::SqliteStore;
use lobstah_tasks::{ChannelSurfaces, IconDue};
use lobstah_telegram::ids;
use lobstah_telegram::topic_icon::{
    BATCH_MAX, PERIOD_MS, ROWS_MAX, Verdict, fetch_due, find_id, retry_at, rotate_after, verdict,
};
use lobstah_telegram::{BotClient, UreqTransport};

/// The quiet seconds after a transient failed edit.
const FAIL_QUIET_S: u64 = 10;

#[derive(Default)]
struct List {
    stickers: Option<Vec<(String, String)>>,
    retry_at: i64,
}

pub struct Icons {
    store: Arc<SqliteStore>,
    client: BotClient<Arc<UreqTransport>>,
    next_at: AtomicI64,
    quiet_until: AtomicI64,
    list: Mutex<List>,
    /// The task whose edit failed last in a transient way. The next pass starts after it.
    last_failed: Mutex<String>,
}

impl Icons {
    pub fn new(store: Arc<SqliteStore>, client: BotClient<Arc<UreqTransport>>) -> Self {
        Self {
            store,
            client,
            next_at: AtomicI64::new(0),
            quiet_until: AtomicI64::new(0),
            list: Mutex::new(List::default()),
            last_failed: Mutex::new(String::new()),
        }
    }

    /// The custom emoji id for `icon`. `None` when the list is not held and not fetchable now, or lacks the emoji.
    fn id_of(&self, icon: Icon, now: i64) -> Option<String> {
        if icon == Icon::Default {
            return Some(String::new());
        }
        let (held, retry) = {
            let l = self.list.lock().unwrap_or_else(PoisonError::into_inner);
            (l.stickers.is_some(), l.retry_at)
        };
        if !held {
            if !fetch_due(held, retry, now) {
                return None;
            }
            let got = self.client.forum_topic_icon_stickers();
            let mut l = self.list.lock().unwrap_or_else(PoisonError::into_inner); // no-mut: the result is stored
            match got {
                Ok(list) => l.stickers = Some(list),
                Err(_) => {
                    l.retry_at = retry_at(now);
                    return None;
                }
            }
        }
        let l = self.list.lock().unwrap_or_else(PoisonError::into_inner);
        let pairs: Vec<(&str, &str)> = l.stickers.as_ref()?.iter().map(|(e, i)| (e.as_str(), i.as_str())).collect();
        find_id(&pairs, icon).map(str::to_owned)
    }

    /// One tick: at most one store read per pass and at most `BATCH_MAX` edits. A permanent failure settles the icon.
    pub fn tick(&self, now: i64) {
        if now < self.next_at.load(Ordering::Relaxed) || now < self.quiet_until.load(Ordering::Relaxed) {
            return;
        }
        self.next_at.store(now.saturating_add(PERIOD_MS), Ordering::Relaxed);
        let Ok(due) = self.store.icons_due(&ids::CHANNEL, ROWS_MAX) else { return };
        let last = self.last_failed.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let due = rotate_after(due, &last, |r| r.task_id.as_str());
        let mut calls = 0_usize; // no-mut: counts up
        for IconDue { task_id: task, surface, icon: want, unknown } in due {
            // A place with ids that are not numbers is skipped.
            let Some((chat, thread)) = ids::ids_of(&surface) else { continue };
            // A topic with an unknown icon that wants no icon is taken as plain: no call is made.
            if unknown && want == Icon::Default {
                let _ = self.store.set_icon(&ids::CHANNEL, &task, want);
                continue;
            }
            if calls >= BATCH_MAX {
                break;
            }
            let Some(id) = self.id_of(want, now) else { continue };
            calls += 1;
            let Err(e) = self.client.set_topic_icon(chat, thread, &id) else {
                let _ = self.store.set_icon(&ids::CHANNEL, &task, want);
                continue;
            };
            match verdict(e.class()) {
                Verdict::Done | Verdict::Settled => {
                    let _ = self.store.set_icon(&ids::CHANNEL, &task, want);
                }
                Verdict::Wait(secs) => {
                    self.quiet_until.store(quiet_until(now, secs), Ordering::Relaxed);
                    return;
                }
                Verdict::Pause => {
                    *self.last_failed.lock().unwrap_or_else(PoisonError::into_inner) = task;
                    self.quiet_until.store(quiet_until(now, FAIL_QUIET_S), Ordering::Relaxed);
                    return;
                }
            }
        }
    }
}
