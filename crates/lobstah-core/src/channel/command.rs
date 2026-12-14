//! Slash commands of one message (SPEC 28). Pure: it splits the text and never keeps it.

/// A command this bot knows. `/delete`, `/purge` and permission changes have no arm: they parse as `Unknown`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Name {
    Tasks,
    New,
    Help,
    Status,
    Done,
    Archive,
    Reopen,
    Stop,
    Esc,
    Rename,
    Star,
    Unstar,
    Run,
    Recover,
    Restart,
}

impl Name {
    /// True for a command that works in a task topic only. `/recover` works in both places.
    #[must_use]
    pub const fn topic_only(self) -> bool {
        !matches!(self, Self::Tasks | Self::New | Self::Help | Self::Recover)
    }
}

/// What a message text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    /// The text does not start with `/`.
    NotACommand,
    /// The name carries the `@suffix` of another bot. The message is ignored quietly.
    OtherBot,
    /// A slash text with no known name.
    Unknown,
    /// A known command and the rest of the line, trimmed.
    Known(Name, &'a str),
}

/// True for slash text that a task topic sends to Claude as typed: no name Lobstah owns, and not `/delete` or `/purge`.
/// A `/run` with text is a known name, so it never passes. Another bot's command never passes.
#[must_use]
pub fn passes_to_claude(text: &str, bot_username: Option<&str>) -> bool {
    if parse_command(text, bot_username) != Command::Unknown {
        return false;
    }
    let head = text.split_whitespace().next().unwrap_or_default();
    let word = head.strip_prefix('/').unwrap_or(head);
    let name = word.split_once('@').map_or(word, |(n, _)| n);
    !(name.eq_ignore_ascii_case("delete") || name.eq_ignore_ascii_case("purge"))
}

pub(crate) const NAMES: [(&str, Name); 15] = [
    ("tasks", Name::Tasks),
    ("new", Name::New),
    ("help", Name::Help),
    ("status", Name::Status),
    ("done", Name::Done),
    ("archive", Name::Archive),
    ("reopen", Name::Reopen),
    ("stop", Name::Stop),
    ("esc", Name::Esc),
    ("rename", Name::Rename),
    ("star", Name::Star),
    ("unstar", Name::Unstar),
    ("run", Name::Run),
    ("recover", Name::Recover),
    ("restart", Name::Restart),
];

/// Splits a message text. The `@suffix` must equal `bot_username` without the case. The rest of the first line
/// and every later line are the argument.
#[must_use]
pub fn parse_command<'a>(text: &'a str, bot_username: Option<&str>) -> Command<'a> {
    if !text.starts_with('/') {
        return Command::NotACommand;
    }
    let (head, rest) = match text.find(char::is_whitespace) {
        Some(at) => text.split_at(at),
        None => (text, ""),
    };
    let word = head.strip_prefix('/').unwrap_or(head);
    let (name, suffix) = match word.split_once('@') {
        Some((n, s)) => (n, Some(s)),
        None => (word, None),
    };
    if let Some(suffix) = suffix {
        match bot_username {
            Some(me) if suffix.eq_ignore_ascii_case(me) && !me.is_empty() => {}
            _ => return Command::OtherBot,
        }
    }
    NAMES
        .iter()
        .find(|(n, _)| name.eq_ignore_ascii_case(n))
        .map_or(Command::Unknown, |(_, known)| Command::Known(*known, rest.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;

    const BOT: Option<&str> = Some("LobstahBot");

    #[test]
    fn the_table() {
        let long = "x".repeat(4096);
        let long_line = format!("/rename {long}");
        let cases: [(&str, Command<'_>); 28] = [
            ("hello", Command::NotACommand),
            (" /done", Command::NotACommand),
            ("", Command::NotACommand),
            ("/done", Command::Known(Name::Done, "")),
            ("/DONE", Command::Known(Name::Done, "")),
            ("/Done  ", Command::Known(Name::Done, "")),
            ("/done@lobstahbot", Command::Known(Name::Done, "")),
            ("/done@LobstahBot now", Command::Known(Name::Done, "now")),
            ("/done@otherbot", Command::OtherBot),
            ("/done@", Command::OtherBot),
            ("/rename   New   title  ", Command::Known(Name::Rename, "New   title")),
            ("/rename", Command::Known(Name::Rename, "")),
            ("/rename \u{1f99e} crab", Command::Known(Name::Rename, "\u{1f99e} crab")),
            ("/rename\nline two", Command::Known(Name::Rename, "line two")),
            (&long_line, Command::Known(Name::Rename, &long)),
            ("/star", Command::Known(Name::Star, "")),
            ("/star@lobstahbot", Command::Known(Name::Star, "")),
            ("/unstar now", Command::Known(Name::Unstar, "now")),
            ("/star@otherbot", Command::OtherBot),
            ("/run ls", Command::Known(Name::Run, "ls")),
            ("/delete", Command::Unknown),
            ("/purge", Command::Unknown),
            ("/delete x", Command::Unknown),
            ("/", Command::Unknown),
            ("/@LobstahBot", Command::Unknown),
            ("/usr/bin/ls", Command::Unknown),
            ("/\u{1f99e}", Command::Unknown),
            ("/tasks", Command::Known(Name::Tasks, "")),
        ];
        assert_eq!(parse_command("/Recover@lobstahbot", BOT), Command::Known(Name::Recover, ""));
        assert!(!passes_to_claude("/recover", BOT));
        for (text, want) in cases {
            assert_eq!(parse_command(text, BOT), want, "{}", text.len());
        }
    }

    #[test]
    fn a_suffix_needs_a_known_bot_name() {
        assert_eq!(parse_command("/done@x", None), Command::OtherBot);
        assert_eq!(parse_command("/done@", Some("")), Command::OtherBot);
        assert_eq!(parse_command("/done", None), Command::Known(Name::Done, ""));
    }

    #[test]
    fn ownership_table() {
        let cases = [
            ("/clear", true),
            ("/compact now", true),
            ("/usr/bin/ls", true),
            ("/", true),
            ("/clear@lobstahbot", true),
            ("/delete", false),
            ("/PURGE x", false),
            ("/delete@LobstahBot", false),
            ("/run ls", false),
            ("/status", false),
            ("/done", false),
            ("/clear@otherbot", false),
            ("hello", false),
        ];
        for (text, want) in cases {
            assert_eq!(passes_to_claude(text, BOT), want, "{text}");
        }
    }

    #[test]
    fn scope() {
        assert!(Name::Done.topic_only() && Name::Run.topic_only());
        assert!(!Name::Tasks.topic_only() && !Name::Help.topic_only() && !Name::New.topic_only());
        assert!(!Name::Recover.topic_only());
    }
}
