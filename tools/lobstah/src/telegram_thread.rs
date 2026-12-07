//! The Telegram poll thread: the start rules, the database offset and the stub handler.
//!
//! An accepted update is consumed and not acted on in this slice. No log line holds a token, a URL or message text.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lobstah_database::SqliteStore;
use lobstah_telegram::{
    API_BASE_ENV, Allowed, BaseUrl, BotClient, GET_UPDATES_TIMEOUT, OffsetError, OffsetStore, Poller, SystemPacer,
    UpdateHandler, UreqTransport, load_token,
};

use crate::daemon::{DB_NAME, log_sink};
use crate::doctor_telegram::{TOKEN_FILE_ENV, token_path};
use crate::folders;
use crate::paths::Dirs;

/// The first backoff step in milliseconds. Only a loopback base honors it, and the e2e sandbox always uses one.
/// A value that does not parse means one second.
pub const BACKOFF_ENV: &str = "LOBSTAH_TELEGRAM_BACKOFF_MS";
const JOIN_LIMIT: Duration = Duration::from_secs(2);

struct DbOffset(SqliteStore);

impl OffsetStore for DbOffset {
    fn load(&self) -> Result<i64, OffsetError> {
        self.0.telegram_offset().map_err(|_| OffsetError)
    }

    fn store(&self, next: i64) -> Result<(), OffsetError> {
        self.0.set_telegram_offset(next).map_err(|_| OffsetError)
    }
}

/// The stub. It logs the update id and does nothing else.
struct Stub<'a>(&'a dyn Fn(&str));

impl UpdateHandler for Stub<'_> {
    fn accepted(&self, update_id: i64) {
        (self.0)(&format!("telegram: update {update_id} accepted"));
    }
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

fn open_store(dirs: &Dirs) -> Option<DbOffset> {
    SqliteStore::open(&dirs.state.join(DB_NAME)).ok().map(DbOffset)
}

/// Starts the poll thread when `telegram.enabled` and `telegram.poll` are both true and everything loads.
/// A failure logs one fixed line and the daemon runs without Telegram.
pub fn start(dirs: &Dirs, stop: &Arc<AtomicBool>) -> Option<JoinHandle<()>> {
    let log = log_sink();
    let text = folders::read_bounded(&dirs.config.join(folders::FILE_NAME)).ok()?;
    let t = lobstah_core::config::parse(&text).ok()?.telegram;
    if !t.enabled {
        return None;
    }
    if !t.poll {
        log("lobstah: telegram polling is off, set telegram.poll to true to start it");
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
    let Some(store) = open_store(dirs) else {
        log("lobstah: telegram is not started: the offset store could not be opened");
        return None;
    };
    let backoff_base = backoff_base(env(BACKOFF_ENV).as_deref(), &base);
    let (stop, allowed) = (Arc::clone(stop), Allowed { user_id: t.user_id, chat_id: t.chat_id });
    let spawned = std::thread::Builder::new().name("telegram-poll".to_owned()).spawn(move || {
        let client = BotClient::new(UreqTransport::new(token, base, GET_UPDATES_TIMEOUT));
        let poller = Poller {
            client: &client,
            store: &store,
            handler: &Stub(&*log),
            pacer: &SystemPacer::default(),
            log: &*log,
            stop: &stop,
            allowed,
            backoff_base,
        };
        poller.run();
    });
    if spawned.is_err() {
        log_sink()("lobstah: telegram is not started: the thread could not be created");
    }
    spawned.ok()
}

/// Waits up to two seconds for the thread. A thread inside a long poll is left to the process exit.
pub fn finish(handle: Option<JoinHandle<()>>) {
    let Some(h) = handle else { return };
    let until = Instant::now() + JOIN_LIMIT;
    while !h.is_finished() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    if h.is_finished() {
        let _ = h.join();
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
    fn the_production_base_ignores_the_backoff_key() {
        let prod = BaseUrl::from_env_value(None).unwrap();
        assert!(prod.is_default());
        assert_eq!(backoff_base(Some("50"), &prod), Duration::from_secs(1));
    }
}
