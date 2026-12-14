//! The command list (Go `LobstahCommands`, `ClaudeCommands`). One list, built beside the dispatcher table.

/// One menu entry: a command name without the slash, and its description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: &'static str,
    pub text: &'static str,
}

const fn item(name: &'static str, text: &'static str) -> Item {
    Item { name, text }
}

/// Commands the dispatcher handles (`command.rs`). Texts are Go's where the command exists in Go.
pub const LOBSTAH: [Item; 15] = [
    item("tasks", "List open tasks"),
    item("new", "Start a new task"),
    item("status", "Show this task's state"),
    item("done", "Mark this task done"),
    item("archive", "Archive this task and close its topic"),
    item("reopen", "Reopen this task"),
    item("stop", "Stop Claude but keep this task open"),
    item("esc", "Interrupt Claude's current turn"),
    item("rename", "Rename this task"),
    item("star", "Pin this task's topic icon a star"),
    item("unstar", "Clear this task's starred icon"),
    item("recover", "Review interrupted work"),
    item("restart", "Bring Claude back up for this task"),
    item("run", "Run a bash command, or pick one Claude suggested"),
    item("help", "Show what Lobstah can do"),
];

/// Claude's own commands. The dispatcher passes them to Claude as typed (decision 31).
pub const CLAUDE: [Item; 5] = [
    item("model", "Claude: switch model for this conversation"),
    item("clear", "Claude: clear the conversation and start fresh"),
    item("compact", "Claude: compact the conversation to free context"),
    item("context", "Claude: show what is using the context window"),
    item("cost", "Claude: show token usage and cost"),
];

/// Names that must never be in the menu: Go-only commands, danger commands and Claude commands that end or switch the session.
pub const NEVER: [&str; 8] = ["delete", "purge", "exit", "quit", "login", "logout", "resume", "start"];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::{Command, parse_command, passes_to_claude};

    fn all() -> impl Iterator<Item = Item> {
        LOBSTAH.into_iter().chain(CLAUDE)
    }

    #[test]
    fn every_menu_command_is_handled_or_passed_to_claude() {
        for i in LOBSTAH {
            let text = ["/", i.name].concat();
            assert!(matches!(parse_command(&text, None), Command::Known(..)), "{}", i.name);
        }
        for i in CLAUDE {
            let text = ["/", i.name].concat();
            assert!(passes_to_claude(&text, None), "{}", i.name);
        }
    }

    #[test]
    fn no_never_name_is_in_the_menu_or_handled() {
        for n in NEVER {
            assert!(all().all(|i| i.name != n), "{n}");
            let text = ["/", n].concat();
            assert!(!matches!(parse_command(&text, None), Command::Known(..)), "{n}");
        }
    }

    #[test]
    fn the_menu_holds_every_dispatcher_command() {
        // No dispatcher command is left out of the menu, so there is no exclusion list.
        for (n, _) in crate::channel::command::NAMES {
            assert!(LOBSTAH.iter().any(|i| i.name == n), "{n}");
        }
    }
}
