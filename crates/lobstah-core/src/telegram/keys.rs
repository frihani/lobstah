//! Durable event keys for the outbox (SPEC 51). A key holds ids only, never text.
//! The outbox key is unique across all tasks, so every key form carries the task id.

use alloc::format;
use alloc::string::String;

/// The key of the reply that closes turn `turn`. A retried `Stop` of the same turn gives the same key.
#[must_use]
pub fn reply_key(task: &str, turn: i64) -> String {
    format!("reply:{task}:{turn}")
}

/// The key of a reply that closes no turn: the last turn id and a stable hash (FNV-1a) of the reply.
#[must_use]
pub fn loose_reply_key(task: &str, last_turn: i64, text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("reply:{task}:{last_turn}:{hash:016x}")
}

/// The key of the error alert of turn `turn` (SPEC 51).
#[must_use]
pub fn error_key(task: &str, turn: i64) -> String {
    format!("error:{task}:{turn}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_stable_and_hold_no_text() {
        assert_eq!(reply_key("t1", 7), "reply:t1:7");
        assert_eq!(error_key("t1", 7), "error:t1:7");
        assert_eq!(error_key("t1", 0), "error:t1:0");
        assert_eq!(loose_reply_key("t1", 3, "same"), loose_reply_key("t1", 3, "same"));
        assert_ne!(loose_reply_key("t1", 3, "a"), loose_reply_key("t1", 3, "b"));
        assert!(!loose_reply_key("t1", 3, "secret").contains("secret"));
    }

    #[test]
    fn every_form_differs_between_tasks() {
        assert_ne!(reply_key("t1", 0), reply_key("t2", 0));
        assert_ne!(error_key("t1", 0), error_key("t2", 0));
        assert_ne!(loose_reply_key("t1", 0, "x"), loose_reply_key("t2", 0, "x"));
    }
}
