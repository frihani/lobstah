//! Card end on Telegram: the neutral pass of `lobstah-chat` over a Telegram channel.
//!
//! The send thread runs `tick` after a quiet step. The pass itself, its lines and its tests are in `lobstah_chat::cards`.

use std::sync::Arc;
use std::sync::mpsc::Sender;

use lobstah_chat::cards::{CardEnd as Pass, Env};
use lobstah_database::SqliteStore;
use lobstah_telegram::{BotClient, TelegramChannel, UreqTransport};

use crate::telegram_outbox::now_ms;
use crate::telegram_permission::side::Telegram;

pub struct CardEnd(Pass);

impl CardEnd {
    pub fn new(store: Arc<SqliteStore>, client: BotClient<Arc<UreqTransport>>, wake: Sender<()>) -> Self {
        // Clearing the buttons reads the chat from the message, so the chat id of the channel is not used.
        let channel = Arc::new(TelegramChannel::new(client, 0));
        let wake = Box::new(move || {
            let _ = wake.send(());
        });
        Self(Pass::new(store, Arc::new(Telegram), channel, Env { now_ms, log: Box::new(|_| {}), wake }))
    }

    /// One pass: clears the buttons of every ended card once and queues its line.
    pub fn tick(&self, now: i64) {
        self.0.tick(now);
    }
}
