//! The pure rules of the Telegram step of `setup` (SPEC 60): the prompts, the `/start` match and the identity pick.

use lobstah_telegram::{BaseUrl, Incoming};

use lobstah_core::telegram::Kind;

pub const HEADING: &str = "\nTelegram (optional; press Enter to skip).";
pub const SKIPPED: &str = "  Skipped. The desktop works without Telegram.";
pub const PROMPT_TOKEN: &str = "  Bot token: ";
pub const PROMPT_CONFIRM: &str = "  Authorize only this identity? [y/N]: ";
pub const NOT_AUTHORIZED: &str = "  Not authorized. Nothing was changed.";
pub const KEPT: &str = "  Telegram settings are unchanged.";
/// Test-only key. With a loopback Telegram base, the value `1` counts stdin as a terminal.
pub const TTY_ENV: &str = "LOBSTAH_SETUP_ASSUME_TTY";

/// True when the step may prompt: stdin is a terminal, or the test key is set and the base is a loopback override.
#[must_use]
pub fn interactive(tty: bool, assume: Option<&str>, base: Option<&str>) -> bool {
    let loopback = BaseUrl::from_env_value(base).is_ok_and(|b| !b.is_default());
    tty || (loopback && assume == Some("1"))
}

#[must_use]
pub fn ask_change(user: i64, chat: i64) -> String {
    format!("  Telegram is set up for user {user} in chat {chat}. Change it? [y/N]: ")
}
pub const TOKEN_REFUSED: &str = "that token was refused";
pub const NO_REACH: &str = "could not reach Telegram; check the network and run `lobstah setup` again";
pub const NO_START: &str = "no /start arrived in time. Send /start to the bot and run `lobstah setup` again";
pub const INPUT_ENDED: &str = "input ended before Telegram setup finished; nothing was changed";
pub const DAEMON_POLLING: &str = "  The daemon is polling Telegram now. Stop the daemon first, then run `lobstah setup` again.\n  \
                                  `lobstah setup --remove` stops it and removes the service.\n  \
                                  The Telegram settings are unchanged.";
pub const CONFLICT: &str = "another program is polling this bot; stop it and run `lobstah setup` again";
pub const NO_POLL: &str = "  The daemon does not poll Telegram until `telegram.poll: true` is set in config.yaml.";
pub const CANNOT_EDIT_EARLY: &str = "config.yaml has a telegram block this program cannot edit; edit it by hand";
pub const NO_DIR: &str = "the config directory is missing or not writable; fix it first";

/// The refusal when the edited text does not read back with the detected ids. It names the path and the ids.
#[must_use]
pub fn cannot_edit(path: &std::path::Path, user: i64, chat: i64) -> String {
    format!(
        "{} cannot be edited safely. Set telegram.enabled: true, telegram.user_id: {user} and telegram.chat_id: {chat} by hand",
        path.display()
    )
}

/// The text for a `getUpdates` failure: a 409 means another poller holds the bot.
#[must_use]
pub fn detect_error(e: &lobstah_telegram::TelegramError) -> &'static str {
    match e {
        lobstah_telegram::TelegramError::Api { code: 409, .. } => CONFLICT,
        _ => NO_REACH,
    }
}
pub const TOPICS_OFF: [&str; 5] = [
    "\n  Topic mode is off for this bot.",
    "  Open @BotFather, choose this bot, then Bot Settings,",
    "  Threads Settings, and turn on Threaded Mode,",
    "  otherwise tasks will run but get no Telegram topics.",
    "",
];

/// The detection window in milliseconds: 30 seconds. The override applies only to a loopback base.
pub const WINDOW_DEFAULT_MS: u64 = 30_000;
/// Test-only override of the window. A loopback Telegram base honors it, the production base does not.
pub const WINDOW_ENV: &str = "LOBSTAH_SETUP_WINDOW_MS";

#[must_use]
pub fn window_ms(value: Option<&str>, loopback: bool) -> u64 {
    let given = value.and_then(|v| v.parse::<u64>().ok()).filter(|v| *v > 0);
    given.filter(|_| loopback).unwrap_or(WINDOW_DEFAULT_MS)
}

#[must_use]
pub fn detected(user: i64, chat: i64) -> String {
    format!("  Detected user {user} in chat {chat}.")
}

#[must_use]
pub fn connected(name: &str) -> String {
    format!("  Connected to @{name}")
}

#[must_use]
pub fn send_start(name: &str) -> String {
    format!("\n  Send /start to @{name} now, then press Enter.\n  ")
}

/// True for `/start` and `/start@<bot>`, with the bot name compared without case.
#[must_use]
pub fn is_start(text: &str, bot: &str) -> bool {
    let t = text.trim();
    match t.strip_prefix("/start") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('@').is_some_and(|n| !bot.is_empty() && n.eq_ignore_ascii_case(bot)),
        None => false,
    }
}

/// The user and chat of the first `/start` message from a person. Every other update is ignored.
#[must_use]
pub fn pick_identity(batch: &[Incoming], bot: &str) -> Option<(i64, i64)> {
    batch.iter().find_map(|i| {
        let f = i.facts;
        let text = i.text()?;
        let ok = f.kind == Kind::Message && !f.sender_is_bot && is_start(text, bot);
        ok.then_some(())?;
        Some((f.sender_id?, f.chat_id?))
    })
}

/// A local answer of `y` or `yes`. Anything else, and an ended input, is no.
#[must_use]
pub fn confirmed(answer: Option<&str>) -> bool {
    answer.is_some_and(|a| matches!(a.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn upd(id: i64, user: i64, bot: bool, chat: i64, text: &str, key: &str) -> Value {
        json!({"update_id": id, key: {"message_id": 1, "from": {"id": user, "is_bot": bot}, "chat": {"id": chat}, "text": text}})
    }

    fn batch(items: &[Value]) -> Vec<Incoming> {
        items.iter().filter_map(lobstah_telegram::incoming).collect()
    }

    #[test]
    fn start_matches_with_and_without_the_bot_name() {
        assert!(is_start("/start", "LobBot"));
        assert!(is_start(" /start\n", "LobBot"));
        assert!(is_start("/start@lobbot", "LobBot"));
        assert!(!is_start("/start@other", "LobBot"));
        assert!(!is_start("/start@", "LobBot"));
        assert!(!is_start("/starting", "LobBot"));
        assert!(!is_start("hello /start", "LobBot"));
        assert!(!is_start("/start@lobbot", ""));
    }

    #[test]
    fn the_first_start_from_a_person_wins() {
        let b = batch(&[
            upd(1, 5, false, 9, "hello", "message"),
            upd(2, 6, true, 9, "/start", "message"),
            upd(3, 7, false, 22, "/start", "message"),
            upd(4, 8, false, 33, "/start", "message"),
        ]);
        assert_eq!(pick_identity(&b, "bot"), Some((7, 22)));
        assert_eq!(pick_identity(&b[3..], "bot"), Some((8, 33)));
    }

    #[test]
    fn a_bot_sender_an_edit_or_other_text_gives_nothing() {
        let b = batch(&[
            upd(1, 6, true, 9, "/start", "message"),
            upd(2, 7, false, 9, "/start", "edited_message"),
            upd(3, 7, false, 9, "/stop", "message"),
        ]);
        assert_eq!(pick_identity(&b, "bot"), None);
    }

    #[test]
    fn the_window_override_needs_a_loopback_base_and_a_positive_number() {
        assert_eq!(window_ms(Some("300"), true), 300);
        assert_eq!(window_ms(Some("300"), false), WINDOW_DEFAULT_MS);
        assert_eq!(window_ms(Some("0"), true), WINDOW_DEFAULT_MS);
        assert_eq!(window_ms(Some("x"), true), WINDOW_DEFAULT_MS);
        assert_eq!(window_ms(None, true), WINDOW_DEFAULT_MS);
    }

    #[test]
    fn r1_a_terminal_or_the_loopback_test_key_makes_the_step_interactive() {
        let loop_base = Some("http://127.0.0.1:9");
        assert!(interactive(true, None, None));
        assert!(interactive(false, Some("1"), loop_base));
        assert!(!interactive(false, Some("1"), None), "the production base ignores the key");
        assert!(!interactive(false, None, loop_base));
        assert!(!interactive(false, Some("0"), loop_base));
    }

    #[test]
    fn only_y_or_yes_confirms() {
        assert!(confirmed(Some("y\n")) && confirmed(Some(" YES ")));
        assert!(!confirmed(Some("n")) && !confirmed(Some("")) && !confirmed(None) && !confirmed(Some("yep")));
    }

    #[test]
    fn the_texts_are_fixed() {
        assert_eq!(detected(7, 22), "  Detected user 7 in chat 22.");
        assert_eq!(connected("b"), "  Connected to @b");
        assert_eq!(send_start("b"), "\n  Send /start to @b now, then press Enter.\n  ");
        assert_eq!(SKIPPED, "  Skipped. The desktop works without Telegram.");
        assert_eq!(NOT_AUTHORIZED, "  Not authorized. Nothing was changed.");
        assert_eq!(KEPT, "  Telegram settings are unchanged.");
        assert_eq!(ask_change(7, 22), "  Telegram is set up for user 7 in chat 22. Change it? [y/N]: ");
        assert_eq!(TOKEN_REFUSED, "that token was refused");
    }
}
