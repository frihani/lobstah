//! The command menu values of Telegram. The install is neutral, in `lobstah_chat::sweeps`.
//! It is written once when polling starts. Never `deleteMyCommands`. Go does not read the menu first.

use lobstah_chat::sweeps::install_menu;
use lobstah_core::channel::menu::{CLAUDE, Item, LOBSTAH};
use lobstah_delivery::CommandSpec;
use lobstah_telegram::{BotClient, BotTransport, TelegramChannel};

/// The one line logged when the menu cannot be set.
pub const FAILED: &str = "lobstah: the telegram command menu could not be set";

/// The wanted menu: the Lobstah commands, then Claude's.
pub fn wanted() -> Vec<Item> {
    LOBSTAH.into_iter().chain(CLAUDE).collect()
}

/// Writes the menu in each scope. The first failure logs one fixed line and stops. It never stops polling.
pub fn install<T: BotTransport + Send + Sync>(client: BotClient<T>, log: &dyn Fn(&str)) {
    let specs: Vec<CommandSpec> = wanted().iter().map(|i| CommandSpec { name: i.name, help: i.text }).collect();
    install_menu(&TelegramChannel::new(client, 0), &specs, FAILED, log);
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_telegram::menu::SCOPES;
    use lobstah_telegram::{Envelope, TelegramError};
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct Fake {
        fail: bool,
        seen: Arc<Mutex<Vec<(String, Value)>>>,
    }

    impl BotTransport for Fake {
        fn call(&self, method: &str, body: &Value, _: Duration) -> Result<Envelope, TelegramError> {
            self.seen.lock().unwrap().push((method.to_owned(), body.clone()));
            if self.fail {
                return Err(TelegramError::Unreachable);
            }
            Ok(Envelope { ok: true, result: Some(json!(true)), error_code: None, description: None, retry_after: None })
        }
    }

    #[test]
    fn install_sets_each_scope_once_with_the_wanted_list() {
        let log_of = Arc::new(Mutex::new(Vec::new()));
        let client = BotClient::new(Fake { fail: false, seen: Arc::clone(&log_of) });
        let lines = RefCell::new(Vec::new());
        install(client, &|l| lines.borrow_mut().push(l.to_owned()));
        let seen = log_of.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        let names: Vec<_> = wanted().iter().map(|i| i.name).collect();
        for ((method, body), scope) in seen.iter().zip(SCOPES) {
            assert_eq!(method, "setMyCommands");
            assert_eq!(body["scope"]["type"], scope);
            let sent: Vec<_> =
                body["commands"].as_array().unwrap().iter().map(|c| c["command"].as_str().unwrap()).collect();
            assert_eq!(sent, names);
        }
        assert!(lines.borrow().is_empty());
    }

    #[test]
    fn a_failure_logs_one_fixed_line_and_stops() {
        let log_of = Arc::new(Mutex::new(Vec::new()));
        let client = BotClient::new(Fake { fail: true, seen: Arc::clone(&log_of) });
        let lines = RefCell::new(Vec::new());
        install(client, &|l| lines.borrow_mut().push(l.to_owned()));
        assert_eq!(log_of.lock().unwrap().len(), 1);
        assert_eq!(*lines.borrow(), ["lobstah: the telegram command menu could not be set"]);
    }
}
