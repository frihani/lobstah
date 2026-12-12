//! The fixed lines and the list shaping: the ported tests of the old `telegram_command.rs` and `telegram_restart.rs`.

use lobstah_core::channel::Outgoing;
use lobstah_tasks::AppError;

use super::restart::ALL as RESTART_ALL;
use super::texts::{ALL, LIST_TITLE, task_line};
use super::*;

#[test]
fn the_fixed_lines_are_short_and_plain() {
    for line in ALL.into_iter().chain(RESTART_ALL) {
        assert!(!line.contains('\u{2014}') && !line.contains('\u{b7}'), "{line}");
        assert!(line.split(['.', ':']).all(|s| s.split_whitespace().count() <= 20), "{line}");
        assert!(line.split_whitespace().count() <= 20, "{line}");
    }
}

#[test]
fn no_neutral_line_names_a_channel() {
    for line in ALL.into_iter().chain(RESTART_ALL) {
        let low = line.to_lowercase();
        assert!(!["topic", "general", "telegram", "slack", "thread"].iter().any(|w| low.contains(w)), "{line}");
    }
}

#[test]
fn a_secret_cut_by_the_title_limit_never_shows() {
    let title = format!("{} ghp_{}", "f".repeat(29), "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6");
    let shown = list_title(&title);
    assert!(!shown.contains("ghp"), "{shown}");
    assert!(shown.starts_with(&"f".repeat(29)));
    assert!(shown.chars().count() <= LIST_TITLE);
}

#[test]
fn a_title_that_ends_in_a_key_does_not_take_the_next_id() {
    let keys = ["password:", "secret=", "api_key:", "authorization:"];
    for key in keys {
        let titles = [format!("deploy {key}"), String::from("second job"), String::from("third job")];
        let ids = ["a1b2c3", "d4e5f6", "c7d8e9"];
        let lines: Vec<Outgoing> =
            (0..3).map(|n| task_line(ids[n], "running idle", 0, &list_title(&titles[n]))).collect();
        let text = Outgoing::lines(&lines);
        let shown: Vec<&str> = text.as_str().lines().collect();
        assert_eq!(shown.len(), 3, "{key}");
        for (line, id) in shown.iter().zip(ids) {
            assert!(line.starts_with(id), "{key}: {line}");
        }
        assert!(shown[0].ends_with(key), "{key}");
    }
}

#[test]
fn a_title_that_is_a_secret_is_still_hidden_in_the_list() {
    let secret = format!("{}{}", concat!("gh", "p_"), "Q".repeat(36));
    let line = task_line("a1b2c3", "running idle", 0, &list_title(&secret));
    assert!(!line.as_str().contains("QQQQ") && !line.as_str().contains("ghp"), "{}", line.as_str());
    assert!(line.as_str().starts_with("a1b2c3 "));
}

#[test]
fn a_token_cut_at_the_store_limit_never_shows_in_the_list() {
    let whole = format!("{} ghp_{}", "f".repeat(60), "aB3dE6gH9jK2mN5pQ8sT1vW4yZ7bC0eF3hJ6");
    for keep in [66_usize, 68, 70, 72] {
        let stored: String = whole.chars().take(keep).collect();
        let shown = list_title(&stored);
        assert!(!shown.contains("ghp") && !shown.contains("aB3"), "{keep}: {shown}");
    }
}

#[test]
fn a_plain_long_title_is_cut_to_the_limit() {
    assert_eq!(list_title(&"x".repeat(100)).chars().count(), LIST_TITLE);
    assert_eq!(list_title("short"), "short");
}

#[test]
fn an_emoji_title_is_cut_on_a_character_boundary() {
    let shown = list_title(&"\u{1f980}".repeat(60));
    assert_eq!(shown.chars().count(), LIST_TITLE);
}

#[test]
fn the_refusals_name_no_input() {
    assert_eq!(esc_line(&Err(AppError::InvalidInput("x"))), ESC_FAILED);
    assert_eq!(lifecycle_error(&AppError::Working), WORKING);
    assert_eq!(lifecycle_error(&AppError::InvalidTransition), IS_ARCHIVED);
    assert_eq!(lifecycle_error(&AppError::Storage), FAILED);
}

#[test]
fn each_attach_result_has_one_reply() {
    assert_eq!(restart_reply(&Ok(true)), Restart::Say(RESTARTING));
    assert_eq!(restart_reply(&Ok(false)), Restart::Say(RUNNING));
    assert_eq!(restart_reply(&Err(AppError::TaskDone)), Restart::Finished);
    assert_eq!(restart_reply(&Err(AppError::RecoveryRequired)), Restart::RecoverCard);
    assert_eq!(restart_reply(&Err(AppError::Runtime)), Restart::Say(FAILED_LINE));
    assert_eq!(restart_reply(&Err(AppError::NotFound)), Restart::Say(FAILED_LINE));
}
