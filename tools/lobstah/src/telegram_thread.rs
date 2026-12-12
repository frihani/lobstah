//! The Telegram poll thread: the start rules, the database offset and the wiring of the handler.
//!
//! No log line holds a token, a URL or message text.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lobstah_chat::inbound::{Intake, Lines, PollLoop, SystemPacer};
use lobstah_chat::sender::{LoopState, SendLoop};
use lobstah_chat::sweeps::{IconPace, Icons, Typing};
use lobstah_database::SqliteStore;
use lobstah_tasks::ChannelInteractionEnds;
use lobstah_tasks::Notifier;
use lobstah_telegram::ids;
use lobstah_telegram::topic_icon::{BATCH_MAX, PERIOD_MS, ROWS_MAX};
use lobstah_telegram::{
    API_BASE_ENV, BaseUrl, BotClient, GET_UPDATES_TIMEOUT, TelegramChannel, TelegramInbound, Token, UreqTransport,
    load_token,
};

use crate::telegram_outbox::{ChannelRest, Db, Notify};

use crate::daemon::{DB_NAME, State, log_sink};
use crate::doctor_telegram::{TOKEN_FILE_ENV, token_path};
use crate::folders;
use crate::paths::Dirs;
use crate::telegram_command::{LOOKUP_FAILED, UNKNOWN};
use crate::telegram_handler::Handler;
use crate::telegram_handler::UNSUPPORTED;
use crate::telegram_inbound::{Allowed, DbCursor};

/// The first backoff step in milliseconds. Only a loopback base honors it, and the e2e sandbox always uses one.
/// A value that does not parse means one second.
pub const BACKOFF_ENV: &str = "LOBSTAH_TELEGRAM_BACKOFF_MS";
/// The one message a topic gets when it replaces a gone one at a reopen (SPEC 28).
const REPLACED_NOTICE: &str = "The old topic was gone. This topic replaces it.";
const JOIN_LIMIT: Duration = Duration::from_secs(2);
/// The receipt text when `telegram.ack_text` is not set (SPEC 23.1).
const ACK_DEFAULT: &str = "\u{1f99e} Ok";

/// True when the place holds Telegram numbers.
fn placed(at: &lobstah_delivery::SurfaceRef) -> bool {
    ids::ids_of(at).is_some()
}

/// The backoff base from the environment value. Zero, text that is not a number, or the production base means one second.
pub fn backoff_base(value: Option<&str>, base: &BaseUrl) -> Duration {
    if base.is_default() {
        return Duration::from_secs(1);
    }
    value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map_or(Duration::from_secs(1), Duration::from_millis)
}

fn open_store(dirs: &Dirs) -> Option<SqliteStore> {
    SqliteStore::open(&dirs.state.join(DB_NAME)).ok()
}

/// Everything the two threads need, checked and loaded. The token is read once.
pub struct Telegram {
    token: Token,
    base: BaseUrl,
    allowed: Allowed,
    backoff_base: Duration,
    store: Arc<SqliteStore>,
    offsets: DbCursor,
    notify: Arc<Notify>,
    cwd: Option<String>,
    woken: Receiver<()>,
}

impl Telegram {
    /// The notifier for the use cases. Its rows reach the send thread through the wake channel.
    pub fn notifier(&self) -> Arc<dyn Notifier> {
        self.notify.fanout()
    }

    /// Starts the poll thread and the send thread. They share one transport, so the token has one owner.
    pub fn spawn(self, stop: &Arc<AtomicBool>, state: Arc<State>) -> Vec<JoinHandle<()>> {
        let log = log_sink();
        let transport = Arc::new(UreqTransport::new(self.token, self.base, GET_UPDATES_TIMEOUT));
        state.set_photo(crate::telegram_photo::PhotoWire {
            client: BotClient::new(Arc::clone(&transport)),
            store: Arc::clone(&self.store),
        });
        let mut handles = Vec::new(); // no-mut: filled below
        let (poll_stop, poll_transport, me_transport, wire_transport) =
            (Arc::clone(stop), Arc::clone(&transport), Arc::clone(&transport), Arc::clone(&transport));
        let (allowed, backoff_base, offsets) = (self.allowed, self.backoff_base, self.offsets);
        let (handler_notify, handler_store, cwd) = (Arc::clone(&self.notify), Arc::clone(&self.store), self.cwd);
        let poll = std::thread::Builder::new().name("telegram-poll".to_owned()).spawn(move || {
            let client = BotClient::new(Arc::clone(&poll_transport));
            let log = log_sink();
            let handler = Handler {
                state,
                notify: handler_notify,
                store: handler_store,
                chat_id: allowed.chat_id,
                cwd,
                log: log_sink(),
                wire: Box::new(BotClient::new(wire_transport)),
                me: Box::new(move || {
                    BotClient::new(Arc::clone(&me_transport)).get_me().ok().and_then(|me| me.username)
                }),
                bot_username: Mutex::new(None),
            };
            crate::telegram_menu::install(client, &*log);
            handler.send_recovery_summary(crate::telegram_outbox::now_ms());
            // no-mut: the loop polls it
            let mut inbound = TelegramInbound::new(BotClient::new(poll_transport));
            let lines = Lines { unsupported: UNSUPPORTED, unknown: UNKNOWN, lookup_failed: LOOKUP_FAILED };
            let channel = ids::CHANNEL;
            let intake = Intake { label: channel.as_str(), allow: allowed.allow(), lines, flows: &handler, log: &*log };
            PollLoop {
                name: ids::CHANNEL.as_str(),
                inbound: &mut inbound,
                cursors: &offsets,
                handler: &intake,
                pacer: &SystemPacer::default(),
                log: &*log,
                stop: &poll_stop,
                backoff_base,
            }
            .run();
        });
        let end_wake = self.notify.wake.clone();
        let (send_stop, db, woken) = (Arc::clone(stop), Db { store: self.store, chat_id: allowed.chat_id }, self.woken);
        let send = std::thread::Builder::new().name("telegram-send".to_owned()).spawn(move || {
            let typing_client = BotClient::new(Arc::clone(&transport));
            let icon_client = BotClient::new(Arc::clone(&transport));
            let end_client = BotClient::new(Arc::clone(&transport));
            let channel = TelegramChannel::new(BotClient::new(transport), allowed.chat_id);
            let log = log_sink();
            // The places are in the surface rows, so the chat id of these channels is not used.
            let (for_typing, for_icons) = (Arc::clone(&db.store), Arc::clone(&db.store));
            let typing = Typing::new(for_typing, Arc::new(TelegramChannel::new(typing_client, 0)), placed);
            let pace = IconPace { period_ms: PERIOD_MS, batch_max: BATCH_MAX, rows_max: ROWS_MAX };
            let icons = Icons::new(for_icons, Arc::new(TelegramChannel::new(icon_client, 0)), placed, pace);
            let ends = crate::telegram_card_end::CardEnd::new(Arc::clone(&db.store), end_client, end_wake);
            let rest = ChannelRest(woken, Some(typing), Some(icons), Some(ends));
            let sender = SendLoop {
                channel: &channel,
                outbox: &db,
                surfaces: &db,
                rest: &rest,
                log: &*log,
                stop: &send_stop,
                replaced_notice: REPLACED_NOTICE,
                backoff_base,
                state: LoopState::default(),
            };
            sender.run();
        });
        for spawned in [poll, send] {
            match spawned {
                Ok(h) => handles.push(h),
                Err(_) => log("lobstah: a telegram thread could not be created"),
            }
        }
        handles
    }
}

/// Checks the start rules: `telegram.enabled` and `telegram.poll` both true, both ids, a good token file and base.
/// A failure logs one fixed line and the daemon runs without Telegram: no topic, no send, no queued row.
pub fn prepare(dirs: &Dirs) -> Option<Telegram> {
    let log = log_sink();
    let text = folders::read_bounded(&dirs.config.join(folders::FILE_NAME)).ok()?;
    let parsed = lobstah_core::config::parse(&text).ok()?;
    let presence_window_s =
        parsed.recovery.terminal_presence_s.unwrap_or(lobstah_core::config::TERMINAL_PRESENCE_DEFAULT_S);
    let t = parsed.telegram;
    if !t.enabled {
        return None;
    }
    if !t.poll {
        log("lobstah: telegram polling is off, telegram.poll is false");
        return None;
    }
    if t.user_id == 0 || t.chat_id == 0 {
        log("lobstah: telegram is not started: telegram.user_id and telegram.chat_id must be set");
        return None;
    }
    let env = |n: &str| std::env::var(n).ok();
    let path = token_path(&t, env(TOKEN_FILE_ENV), env("HOME").as_deref());
    let Ok(token) = load_token(Path::new(&path), rustix::process::getuid().as_raw()) else {
        log("lobstah: telegram is not started: the token file could not be used");
        return None;
    };
    let Ok(base) = BaseUrl::from_env_value(env(API_BASE_ENV).as_deref()) else {
        log("lobstah: telegram is not started: the API base setting is refused");
        return None;
    };
    let (Some(store), Some(offs)) = (open_store(dirs), open_store(dirs)) else {
        log("lobstah: telegram is not started: the store could not be opened");
        return None;
    };
    let backoff_base = backoff_base(env(BACKOFF_ENV).as_deref(), &base);
    let (wake, woken) = std::sync::mpsc::channel();
    let allowed = Allowed { user_id: t.user_id, chat_id: t.chat_id };
    let cwd = match folders::load(&dirs.config, env("HOME").as_deref()) {
        folders::Loaded::Plan(plan) => Some(plan.root),
        _ => None,
    };
    let store = Arc::new(store);
    let ack_text = t.ack_text.clone().unwrap_or_else(|| ACK_DEFAULT.to_owned());
    let notify = Arc::new(Notify {
        store: Arc::clone(&store),
        wake,
        log: log_sink(),
        allow_text: !base.is_default(),
        ack_text,
        chat_id: t.chat_id,
        permission_cards: t.permission_cards,
        presence_window_s,
        close_after_s: t.close_after_s(),
        permission_expiry_ms: crate::telegram_permission::expiry_ms(
            env(crate::telegram_permission::EXPIRY_ENV).as_deref(),
            !base.is_default(),
        ),
    });
    // A hook that waited on the old daemon is gone, so no interaction stays pending across a start.
    if store.interaction_cancel_all(&ids::CHANNEL, crate::telegram_outbox::now_ms()).is_err() {
        log("lobstah: telegram interactions could not be cancelled at start");
    }
    Some(Telegram { token, base, allowed, backoff_base, store, offsets: DbCursor(offs), notify, cwd, woken })
}

/// Waits up to two seconds in all for the threads. A thread inside a long poll is left to the process exit.
pub fn finish(handles: Vec<JoinHandle<()>>) {
    let until = Instant::now() + JOIN_LIMIT;
    for h in handles {
        while !h.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        if h.is_finished() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loopback() -> BaseUrl {
        BaseUrl::from_env_value(Some("http://127.0.0.1:9")).unwrap()
    }

    #[test]
    fn the_backoff_base_parses_or_defaults() {
        let base = loopback();
        assert_eq!(backoff_base(None, &base), Duration::from_secs(1));
        assert_eq!(backoff_base(Some("50"), &base), Duration::from_millis(50));
        for bad in ["", "x", "0", "-5", "1.5"] {
            assert_eq!(backoff_base(Some(bad), &base), Duration::from_secs(1), "{bad}");
        }
    }

    #[test]
    fn default_enabled_without_ids_or_a_token_does_not_start_and_calls_nothing() {
        let missing = "/nonexistent-dir/lobstah-token";
        for (name, text) in [
            ("none", "version: 1\n".to_owned()),
            ("user_only", "telegram:\n  user_id: 1\n".to_owned()),
            ("chat_only", "telegram:\n  chat_id: 2\n".to_owned()),
            ("no_token", format!("telegram:\n  user_id: 1\n  chat_id: 2\n  token_file: {missing}\n")),
        ] {
            let dir = crate::testdir::TestDir::new();
            std::fs::write(dir.0.join(folders::FILE_NAME), text).unwrap();
            let dirs = Dirs { config: dir.0.clone(), state: dir.0.join("state") };
            assert!(prepare(&dirs).is_none(), "{name}");
        }
    }

    #[test]
    fn an_explicit_false_poll_does_not_start() {
        let dir = crate::testdir::TestDir::new();
        let text = "telegram:\n  poll: false\n  user_id: 1\n  chat_id: 2\n  token_file: /nonexistent-dir/t\n";
        std::fs::write(dir.0.join(folders::FILE_NAME), text).unwrap();
        assert!(prepare(&Dirs { config: dir.0.clone(), state: dir.0.join("state") }).is_none());
    }

    #[test]
    fn the_production_base_ignores_the_backoff_key() {
        let prod = BaseUrl::from_env_value(None).unwrap();
        assert!(prod.is_default());
        assert_eq!(backoff_base(Some("50"), &prod), Duration::from_secs(1));
    }
}
