//! Inline-button calls (T6): the keyboard of a card, the callback answer and the clearing of buttons.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{BotClient, BotTransport};
use crate::error::TelegramError;

/// One inline button. `text` is a redacted label, `callback_data` is made by `lobstah_core::telegram::callback`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Button {
    pub text: String,
    pub callback_data: String,
}

/// The keyboard and card of a queued row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardSend {
    pub card_id: i64,
    /// Compact JSON of redacted labels and callback data.
    pub keyboard: String,
}

/// The stored form of a keyboard: compact JSON, one button per row.
#[must_use]
pub fn keyboard_json(buttons: &[Button]) -> String {
    let rows: Vec<Vec<&Button>> = buttons.iter().map(|b| vec![b]).collect();
    serde_json::to_string(&rows).unwrap_or_else(|_| "[]".to_owned())
}

/// The buttons of a stored keyboard, or `None` when it does not parse.
#[must_use]
pub fn parse_keyboard(text: &str) -> Option<Vec<Vec<Button>>> {
    serde_json::from_str(text).ok()
}

impl<T: BotTransport> BotClient<T> {
    /// Answers a callback query with a short fixed text. It never takes text from an update.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn answer_callback_query(&self, query_id: &str, text: &str) -> Result<(), TelegramError> {
        self.call("answerCallbackQuery", &json!({"callback_query_id": query_id, "text": text})).map(|_| ())
    }

    /// Removes the inline buttons of one message.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error.
    pub fn clear_buttons(&self, chat_id: i64, message_id: i64) -> Result<(), TelegramError> {
        let body = json!({"chat_id": chat_id, "message_id": message_id, "reply_markup": {"inline_keyboard": []}});
        self.call("editMessageReplyMarkup", &body).map(|_| ())
    }
}

pub(crate) fn keyboard_value(rows: &[Vec<Button>]) -> Value {
    json!({"inline_keyboard": rows})
}
