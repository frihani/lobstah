//! The command menu install. It runs once when polling starts. It never deletes a command.

use lobstah_delivery::{Channel, CommandSpec};

/// Writes the menu once. A failure logs `failed_line` and stops. It never stops polling and never retries.
pub fn install_menu(channel: &dyn Channel, commands: &[CommandSpec], failed_line: &str, log: &dyn Fn(&str)) {
    if channel.sync_commands(commands).is_err() {
        log(failed_line);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use lobstah_delivery::DeliveryError;

    use super::super::fake::{Fake, Log, lock};
    use super::*;

    const LINE: &str = "fixed failure line";

    fn specs() -> Vec<CommandSpec> {
        vec![CommandSpec { name: "a", help: "first" }, CommandSpec { name: "b", help: "second" }]
    }

    fn run(script: Vec<Result<(), DeliveryError>>) -> (Vec<String>, Vec<String>) {
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake::new(&log);
        lock(&fake.menu).extend(script);
        let lines = Mutex::new(Vec::new());
        install_menu(&*fake, &specs(), LINE, &|l| lock(&lines).push(l.to_owned()));
        let (calls, said) = (lock(&log).clone(), lock(&lines).clone());
        (calls, said)
    }

    #[test]
    fn the_menu_is_written_once_with_the_whole_list_and_logs_nothing() {
        let (calls, said) = run(vec![]);
        assert_eq!(calls, ["sync_commands 2"]);
        assert!(said.is_empty());
    }

    #[test]
    fn a_failure_logs_one_fixed_line_and_stops() {
        for why in [DeliveryError::Down("x".into()), DeliveryError::Auth, DeliveryError::Rejected("y".into())] {
            let (calls, said) = run(vec![Err(why)]);
            assert_eq!(calls, ["sync_commands 2"]);
            assert_eq!(said, [LINE]);
        }
    }

    #[test]
    fn the_install_only_writes_so_it_never_deletes_a_command() {
        // The fake panics on any other call, and the contract has no delete.
        let (calls, _) = run(vec![Err(DeliveryError::Gone)]);
        assert_eq!(calls.len(), 1);
    }
}
