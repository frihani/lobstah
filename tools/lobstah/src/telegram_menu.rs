//! The command menu, written once when polling starts. Never `deleteMyCommands`. Go does not read the menu first.

use lobstah_core::channel::menu::{CLAUDE, Item, LOBSTAH};
use lobstah_telegram::menu::SCOPES;
use lobstah_telegram::{BotClient, BotTransport};

/// The wanted menu: the Lobstah commands, then Claude's.
pub fn wanted() -> Vec<Item> {
    LOBSTAH.into_iter().chain(CLAUDE).collect()
}

/// Writes the menu in each scope. The first failure logs one fixed line and stops. It never stops polling.
pub fn install<T: BotTransport>(client: &BotClient<T>, log: &dyn Fn(&str)) {
    let items = wanted();
    for scope in SCOPES {
        if client.set_my_commands(scope, &items).is_err() {
            log("lobstah: the telegram command menu could not be set");
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_telegram::{Envelope, TelegramError};
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    struct Fake {
        fail: bool,
        seen: Rc<RefCell<Vec<(String, Value)>>>,
    }

    impl BotTransport for Fake {
        fn call(&self, method: &str, body: &Value, _: Duration) -> Result<Envelope, TelegramError> {
            self.seen.borrow_mut().push((method.to_owned(), body.clone()));
            if self.fail {
                return Err(TelegramError::Unreachable);
            }
            Ok(Envelope { ok: true, result: Some(json!(true)), error_code: None, description: None, retry_after: None })
        }
    }

    #[test]
    fn install_sets_each_scope_once_with_the_wanted_list() {
        let log_of = Rc::new(RefCell::new(Vec::new()));
        let client = BotClient::new(Fake { fail: false, seen: Rc::clone(&log_of) });
        let lines = RefCell::new(Vec::new());
        install(&client, &|l| lines.borrow_mut().push(l.to_owned()));
        let seen = log_of.borrow().clone();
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
        let log_of = Rc::new(RefCell::new(Vec::new()));
        let client = BotClient::new(Fake { fail: true, seen: Rc::clone(&log_of) });
        let lines = RefCell::new(Vec::new());
        install(&client, &|l| lines.borrow_mut().push(l.to_owned()));
        assert_eq!(log_of.borrow().len(), 1);
        assert_eq!(*lines.borrow(), ["lobstah: the telegram command menu could not be set"]);
    }
}
