//! The typing indicator sweep. It runs inside the send thread's rest steps, so there is no timer thread.
//! It never writes the store and never queues a row. A failure is ignored. No log line, no text.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lobstah_core::channel::typing::{ACTION, PASS_MAX, batch_len, next_pass, pass_due, quiet_until};
use lobstah_database::SqliteStore;
use lobstah_tasks::ChannelSurfaces;
use lobstah_telegram::ids;
use lobstah_telegram::{BotClient, TelegramError, UreqTransport};

pub struct Typing {
    pub store: Arc<SqliteStore>,
    pub client: BotClient<Arc<UreqTransport>>,
    next_at: AtomicI64,
    quiet_until: AtomicI64,
    /// The (chat id, thread id) pairs of the current pass that have no call yet.
    pending: Mutex<Vec<(i64, i64)>>,
}

impl Typing {
    pub const fn new(store: Arc<SqliteStore>, client: BotClient<Arc<UreqTransport>>) -> Self {
        Self {
            store,
            client,
            next_at: AtomicI64::new(0),
            quiet_until: AtomicI64::new(0),
            pending: Mutex::new(Vec::new()),
        }
    }

    /// One tick: at most one store read (at the start of a pass) and at most two calls. No lock is held on a call.
    pub fn tick(&self, now: i64) {
        let batch: Vec<(i64, i64)> = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner); // no-mut: refilled and drained
            if pending.is_empty() {
                if !pass_due(now, self.next_at.load(Ordering::Relaxed), self.quiet_until.load(Ordering::Relaxed)) {
                    return;
                }
                self.next_at.store(next_pass(now), Ordering::Relaxed);
                match self.store.surfaces_working(&ids::CHANNEL, PASS_MAX) {
                    Ok(rows) => *pending = rows.iter().filter_map(ids::ids_of).collect(),
                    Err(_) => return,
                }
            }
            let n = batch_len(pending.len());
            pending.drain(..n).collect()
        };
        for (chat_id, thread_id) in batch {
            if let Err(TelegramError::Api { retry_after: Some(secs), .. }) =
                self.client.send_chat_action(chat_id, thread_id, ACTION)
            {
                self.quiet_until.store(quiet_until(now, secs), Ordering::Relaxed);
                self.pending.lock().unwrap_or_else(PoisonError::into_inner).clear();
                return;
            }
        }
    }
}
