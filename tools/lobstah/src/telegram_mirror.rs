//! What a mirrored reply and an error alert put in the outbox. Text goes through `Outgoing::new`, so it is redacted.

use lobstah_chat::sender::RowKind;
use lobstah_core::channel::{MESSAGE_UNITS, Outgoing, split};
use lobstah_core::ids::TaskId;

use crate::telegram_outbox::Notify;

/// The one line of an error alert. It holds no detail from the system.
pub const ERROR_ALERT: &str = "Claude stopped with an error. Open the task to check it.";

/// The redacted chunks of a reply, in order. A reply with no text gives none.
pub fn reply_chunks(text: &str) -> Vec<Outgoing> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    split(&Outgoing::new(text), MESSAGE_UNITS)
}

impl Notify {
    /// Queues a completed reply as silent messages under one event key. A known key queues nothing.
    pub fn mirror_reply(&self, id: &TaskId, text: &str, key: &str) {
        let chunks = reply_chunks(text);
        if !chunks.is_empty() {
            self.queue_keyed(id, RowKind::Message, &chunks, Some(key), false);
        }
    }

    /// Queues the fixed error alert, not silent, under one event key.
    pub fn mirror_error(&self, id: &TaskId, key: &str) {
        self.queue_keyed(id, RowKind::Message, &[Outgoing::new(ERROR_ALERT)], Some(key), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lobstah_core::channel::utf16_len;

    // A fake key built here: AKIA plus 16 upper-case letters and digits.
    fn fake_aws() -> String {
        format!("AKIA{}", "ABCDEFGH12345678")
    }

    #[test]
    fn an_aws_key_and_a_bearer_token_are_redacted() {
        let aws = fake_aws();
        let text = format!("key {aws} and Authorization: Bearer abcdefghijklmnop1234567890");
        let chunks = reply_chunks(&text);
        let all: String = chunks.iter().map(Outgoing::as_str).collect();
        assert!(!all.contains(&aws), "{all}");
        assert!(!all.contains("abcdefghijklmnop1234567890"), "{all}");
    }

    #[test]
    fn a_long_reply_splits_into_ordered_chunks_within_the_limit() {
        let text: String = (0..9000).map(|i| char::from(b'a' + u8::try_from(i % 26).unwrap_or(0))).collect();
        let chunks = reply_chunks(&text);
        assert_eq!(chunks.len(), 3);
        assert!(chunks.iter().all(|c| utf16_len(c.as_str()) <= MESSAGE_UNITS));
        let joined: String = chunks.iter().map(Outgoing::as_str).collect();
        assert_eq!(joined, text);
    }

    #[test]
    fn an_empty_reply_gives_no_chunk() {
        assert!(reply_chunks("").is_empty());
        assert!(reply_chunks(" \n ").is_empty());
    }
}
