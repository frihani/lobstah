//! The Telegram side of the command menu: the scopes and the Bot API limits. Pure.

/// The scopes the menu is written to, in order. Go writes both (`api.go` `InstallCommandMenu`).
pub const SCOPES: [&str; 2] = ["all_private_chats", "default"];
/// Telegram's limit for a command name.
pub const NAME_MAX: usize = 32;
/// Telegram's limit for a description.
pub const TEXT_MAX: usize = 256;

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_core::channel::menu::{CLAUDE, Item, LOBSTAH};

    fn all() -> impl Iterator<Item = Item> {
        LOBSTAH.into_iter().chain(CLAUDE)
    }

    #[test]
    fn names_and_texts_fit_telegram_limits_and_are_unique() {
        for (at, i) in all().enumerate() {
            assert!((1..=NAME_MAX).contains(&i.name.len()), "{}", i.name);
            assert!(i.name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'), "{}", i.name);
            assert!((1..=TEXT_MAX).contains(&i.text.chars().count()), "{}", i.name);
            assert!(all().skip(at + 1).all(|o| o.name != i.name), "{}", i.name);
        }
    }
}
