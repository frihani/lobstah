//! `sendPhoto` (SPEC 79.2 rules 6, 9 and 10): one multipart request, no retry, no outbox.

use lobstah_core::telegram::Outgoing;

use crate::client::{BotClient, BotTransport, result_of};
use crate::error::TelegramError;
use crate::multipart::{FilePart, build};
use crate::topics::{MessageSent, SEND_TIMEOUT};

/// The content type for a file name. Anything unknown is a plain byte stream, and Telegram decides.
fn content_type(filename: &str) -> &'static str {
    let ext = filename.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

impl<T: BotTransport> BotClient<T> {
    /// Sends one photo into a topic. A `thread_id` of 0 sends no thread id. An absent caption sends no field.
    ///
    /// The caption is already redacted by its type. The bytes are not text and are sent as given.
    /// The call is made once. It never retries. `filename` is already redacted. The content type comes from
    /// `original`, the name before redaction.
    ///
    /// # Errors
    ///
    /// Fails with the mapped transport or API error, or `BadResponse` when the reply has no message id.
    pub fn send_photo(
        &self,
        chat_id: i64,
        thread_id: i64,
        caption: Option<&Outgoing>,
        filename: &str,
        original: &str,
        data: &[u8],
    ) -> Result<MessageSent, TelegramError> {
        let (chat, thread) = (chat_id.to_string(), thread_id.to_string());
        let mut fields: Vec<(&str, &str)> = vec![("chat_id", &chat)]; // no-mut: the optional fields are pushed below
        if thread_id > 0 {
            fields.push(("message_thread_id", &thread));
        }
        if let Some(c) = caption {
            fields.push(("caption", c.as_str()));
        }
        let file = FilePart { field: "photo", filename, content_type: content_type(original), data };
        let form = build(&fields, &file).ok_or(TelegramError::BadResponse)?;
        let env = self.transport().upload("sendPhoto", &form.content_type, &form.body, SEND_TIMEOUT)?;
        let result = result_of(env)?;
        let message_id =
            result.get("message_id").and_then(serde_json::Value::as_i64).ok_or(TelegramError::BadResponse)?;
        Ok(MessageSent { message_id })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::Envelope;
    use std::sync::Mutex;
    use std::time::Duration;

    struct Up(Mutex<Vec<(String, String, Vec<u8>)>>, &'static str);

    impl BotTransport for Up {
        fn call(&self, _m: &str, _b: &serde_json::Value, _t: Duration) -> Result<Envelope, TelegramError> {
            Err(TelegramError::BadResponse)
        }

        fn upload(&self, m: &str, ct: &str, body: &[u8], _t: Duration) -> Result<Envelope, TelegramError> {
            self.0.lock().unwrap().push((m.to_owned(), ct.to_owned(), body.to_vec()));
            Envelope::from_body(200, self.1.as_bytes(), &crate::tests::token())
        }
    }

    #[test]
    fn one_upload_no_caption_field_and_no_retry_on_an_api_error() {
        let ok = BotClient::new(Up(Mutex::default(), r#"{"ok":true,"result":{"message_id":7}}"#));
        let sent = ok.send_photo(22, 5, None, "a.png", "a.png", b"AB").unwrap();
        assert_eq!(sent.message_id, 7);
        let calls = ok.transport().0.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let body = String::from_utf8(calls[0].2.clone()).unwrap();
        assert!(body.contains("name=\"message_thread_id\"\r\n\r\n5\r\n"));
        assert!(!body.contains("name=\"caption\""));
        drop(calls);
        let bad = BotClient::new(Up(Mutex::default(), r#"{"ok":false,"error_code":400,"description":"x"}"#));
        assert!(bad.send_photo(22, 0, None, "a.png", "a.png", b"AB").is_err());
        assert_eq!(bad.transport().0.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_content_type_comes_from_the_original_name() {
        let ok = BotClient::new(Up(Mutex::default(), r#"{"ok":true,"result":{"message_id":7}}"#));
        ok.send_photo(22, 5, None, "[redacted]", "x.png", b"AB").unwrap();
        let body = String::from_utf8(ok.transport().0.lock().unwrap()[0].2.clone()).unwrap();
        assert!(body.contains("filename=\"[redacted]\"\r\nContent-Type: image/png"));
    }

    #[test]
    fn the_content_type_follows_the_extension() {
        assert_eq!(content_type("a.PNG"), "image/png");
        assert_eq!(content_type("a.jpeg"), "image/jpeg");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }
}
