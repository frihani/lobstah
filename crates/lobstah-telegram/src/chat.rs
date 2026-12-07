//! Two small calls: the chat action (the typing indicator) and the command menu. Short timeouts, no retry here.

use std::time::Duration;

use lobstah_core::telegram::menu::Item;
use serde_json::json;

use crate::client::{BotClient, BotTransport, result_of};
use crate::error::TelegramError;

/// The timeout of one `sendChatAction`. The indicator is cosmetic and must not hold the send loop.
pub const CHAT_ACTION_TIMEOUT: Duration = Duration::from_secs(2);
/// The timeout of one `setMyCommands`.
pub const MENU_TIMEOUT: Duration = Duration::from_secs(10);

impl<T: BotTransport> BotClient<T> {
    /// Shows `action` in a topic for about five seconds. A `thread_id` of 0 sends it to the chat with no thread.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn send_chat_action(&self, chat_id: i64, thread_id: i64, action: &str) -> Result<(), TelegramError> {
        let mut body = json!({"chat_id": chat_id, "action": action}); // no-mut: the thread key is added below
        if thread_id > 0 {
            body["message_thread_id"] = json!(thread_id);
        }
        result_of(self.transport().call("sendChatAction", &body, CHAT_ACTION_TIMEOUT)?).map(|_| ())
    }

    /// Replaces the bot's command menu in one scope (`all_private_chats` or `default`).
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn set_my_commands(&self, scope: &str, items: &[Item]) -> Result<(), TelegramError> {
        let commands: Vec<_> = items.iter().map(|i| json!({"command": i.name, "description": i.text})).collect();
        let body = json!({"scope": {"type": scope}, "commands": commands});
        result_of(self.transport().call("setMyCommands", &body, MENU_TIMEOUT)?).map(|_| ())
    }
}
