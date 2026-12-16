//! Forum topic and message calls (T3). Plain text only: SPEC 52 and 81.4 name no parse mode, so none is sent.

use std::time::Duration;

use crate::failure::{Class, Failure, classify_failure};
use lobstah_core::channel::{Outgoing, Title};
use serde_json::{Value, json};

use crate::cards::Button;
use crate::client::{BotClient, BotTransport, result_of};
use crate::error::TelegramError;

/// The timeout of one send attempt (SPEC 81.4 rule 11).
pub const SEND_TIMEOUT: Duration = Duration::from_secs(30);
/// The timeout of the icon calls. The icon is cosmetic and must not hold the send loop.
pub const ICON_TIMEOUT: Duration = Duration::from_secs(5);
/// The timeout of the clear call of the card-end pass, so a slow reply cannot hold the send loop.
pub const CLEAR_TIMEOUT: Duration = Duration::from_secs(5);

/// A topic that was created. `thread_id` is Telegram's `message_thread_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopicCreated {
    pub thread_id: i64,
}

/// A message that was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageSent {
    pub message_id: i64,
}

impl TelegramError {
    /// The class of this failure for the send loop.
    #[must_use]
    pub fn class(&self) -> Class {
        classify_failure(&match self {
            Self::TokenRejected => Failure::TokenRejected,
            Self::Api { code, description, retry_after } => {
                Failure::Api { code: *code, description, retry_after: *retry_after }
            }
            _ => Failure::Transport,
        })
    }
}

fn id_of(result: &Value, field: &str) -> Result<i64, TelegramError> {
    result.get(field).and_then(Value::as_i64).ok_or(TelegramError::BadResponse)
}

impl<T: BotTransport> BotClient<T> {
    pub(crate) fn call(&self, method: &str, body: &Value) -> Result<Value, TelegramError> {
        result_of(self.transport().call(method, body, SEND_TIMEOUT)?)
    }

    /// # Errors
    ///
    /// Fails with the mapped transport or API error, or `BadResponse` when the reply has no thread id.
    pub fn create_forum_topic(&self, chat_id: i64, title: &Title) -> Result<TopicCreated, TelegramError> {
        let r = self.call("createForumTopic", &json!({"chat_id": chat_id, "name": title.as_str()}))?;
        Ok(TopicCreated { thread_id: id_of(&r, "message_thread_id")? })
    }

    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn edit_forum_topic(&self, chat_id: i64, thread_id: i64, title: &Title) -> Result<(), TelegramError> {
        let body = json!({"chat_id": chat_id, "message_thread_id": thread_id, "name": title.as_str()});
        self.call("editForumTopic", &body).map(|_| ())
    }

    /// Sets the icon of a topic. An empty `icon_id` removes the icon (Go `SetTopicIcon`). The name is not sent.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn set_topic_icon(&self, chat_id: i64, thread_id: i64, icon_id: &str) -> Result<(), TelegramError> {
        let body = json!({"chat_id": chat_id, "message_thread_id": thread_id, "icon_custom_emoji_id": icon_id});
        result_of(self.transport().call("editForumTopic", &body, ICON_TIMEOUT)?).map(|_| ())
    }

    /// Removes the inline buttons of one message with the short [`CLEAR_TIMEOUT`]. Used by the card-end pass only.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn clear_buttons_quick(&self, chat_id: i64, message_id: i64) -> Result<(), TelegramError> {
        let body = json!({"chat_id": chat_id, "message_id": message_id, "reply_markup": {"inline_keyboard": []}});
        result_of(self.transport().call("editMessageReplyMarkup", &body, CLEAR_TIMEOUT)?).map(|_| ())
    }

    /// The icons Telegram allows for a topic, as (emoji, custom emoji id) pairs.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error, or `BadResponse` when the reply is not a list.
    pub fn forum_topic_icon_stickers(&self) -> Result<Vec<(String, String)>, TelegramError> {
        let r = result_of(self.transport().call("getForumTopicIconStickers", &json!({}), ICON_TIMEOUT)?)?;
        let list = r.as_array().ok_or(TelegramError::BadResponse)?;
        let pair =
            |s: &Value| Some((s.get("emoji")?.as_str()?.to_owned(), s.get("custom_emoji_id")?.as_str()?.to_owned()));
        Ok(list.iter().filter_map(pair).collect())
    }

    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn close_forum_topic(&self, chat_id: i64, thread_id: i64) -> Result<(), TelegramError> {
        self.call("closeForumTopic", &json!({"chat_id": chat_id, "message_thread_id": thread_id})).map(|_| ())
    }

    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn delete_forum_topic(&self, chat_id: i64, thread_id: i64) -> Result<(), TelegramError> {
        self.call("deleteForumTopic", &json!({"chat_id": chat_id, "message_thread_id": thread_id})).map(|_| ())
    }

    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn reopen_forum_topic(&self, chat_id: i64, thread_id: i64) -> Result<(), TelegramError> {
        self.call("reopenForumTopic", &json!({"chat_id": chat_id, "message_thread_id": thread_id})).map(|_| ())
    }

    /// Sends plain text into a topic. A `thread_id` of 0 sends it to General, with no thread id.
    ///
    /// `silent` sets `disable_notification`.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error, or `BadResponse` when the reply has no message id.
    pub fn send_message(
        &self,
        chat_id: i64,
        thread_id: i64,
        text: &Outgoing,
        silent: bool,
    ) -> Result<MessageSent, TelegramError> {
        self.send_with_keyboard(chat_id, thread_id, text, silent, None)
    }

    /// Like `send_message`, with an optional inline keyboard (`reply_markup.inline_keyboard`).
    ///
    /// # Errors
    ///
    /// Same as `send_message`.
    pub fn send_with_keyboard(
        &self,
        chat_id: i64,
        thread_id: i64,
        text: &Outgoing,
        silent: bool,
        keyboard: Option<&[Vec<Button>]>,
    ) -> Result<MessageSent, TelegramError> {
        let mut body = json!({"chat_id": chat_id, "text": text.as_str(), "disable_notification": silent}); // no-mut: keys are added below
        // Thread 0 means no thread: a reply in General omits the key.
        if thread_id > 0 {
            body["message_thread_id"] = json!(thread_id);
        }
        if let Some(rows) = keyboard {
            body["reply_markup"] = crate::cards::keyboard_value(rows);
        }
        Ok(MessageSent { message_id: id_of(&self.call("sendMessage", &body)?, "message_id")? })
    }
}
