//! The class of a send failure: retry, topic gone, ignore or drop (SPEC 81.4 rule 9, SPEC 48).
//! SPEC 81.4 does not define the classification. The table below is ours.

use alloc::string::String;

/// The Bot API texts that mean a topic no longer exists. Compared ignoring case.
/// `MESSAGE THREAD NOT FOUND` is the `sendMessage` answer and `TOPIC_ID_INVALID` the `editForumTopic` answer.
/// Both come from the Go original. `TOPIC_DELETED` is our addition and is not verified against Telegram.
pub const TOPIC_GONE_TEXTS: [&str; 3] = ["MESSAGE THREAD NOT FOUND", "TOPIC_ID_INVALID", "TOPIC_DELETED"];
/// The text of a close or reopen that asks for the state a topic already has. It counts as success.
const NOT_MODIFIED: &str = "TOPIC_NOT_MODIFIED";

/// What went wrong, in the terms the classifier needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure<'a> {
    /// No reply, a timeout, a bad reply or a reply over the cap.
    Transport,
    Api {
        code: i64,
        description: &'a str,
        retry_after: Option<u64>,
    },
    TokenRejected,
}

/// What the send loop does about a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Try again later. `after_secs` is the `retry_after` of a 429.
    Retry { after_secs: Option<u64> },
    /// The topic is gone: create it again once and send again.
    TopicGone,
    /// The state asked for is already there. The call counts as done.
    AlreadyDone,
    /// Drop the row, and the rest of its message.
    Drop,
    /// The token is rejected. Stop the loop.
    Stop,
}

/// The class of one failure. Network and timeout, 5xx and 429 retry. A gone topic recreates. Other 4xx drop.
#[must_use]
pub fn classify_failure(f: &Failure<'_>) -> Class {
    match *f {
        Failure::Transport => Class::Retry { after_secs: None },
        Failure::TokenRejected => Class::Stop,
        Failure::Api { code: 429, retry_after, .. } => Class::Retry { after_secs: retry_after },
        Failure::Api { code: 500..=599, .. } => Class::Retry { after_secs: None },
        Failure::Api { code: 400, description, .. } => {
            let up: String = description.to_ascii_uppercase();
            if TOPIC_GONE_TEXTS.iter().any(|t| up.contains(t)) {
                Class::TopicGone
            } else if up.contains(NOT_MODIFIED) {
                Class::AlreadyDone
            } else {
                Class::Drop
            }
        }
        Failure::Api { .. } => Class::Drop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(code: i64, description: &str, retry_after: Option<u64>) -> Class {
        classify_failure(&Failure::Api { code, description, retry_after })
    }

    #[test]
    fn the_table() {
        let retry = Class::Retry { after_secs: None };
        assert_eq!(classify_failure(&Failure::Transport), retry);
        assert_eq!(classify_failure(&Failure::TokenRejected), Class::Stop);
        assert_eq!(api(429, "Too Many Requests", Some(7)), Class::Retry { after_secs: Some(7) });
        assert_eq!(api(429, "", None), retry);
        for code in [500, 502, 503, 599] {
            assert_eq!(api(code, "", None), retry, "{code}");
        }
        assert_eq!(api(400, "Bad Request: message thread not found", None), Class::TopicGone);
        assert_eq!(api(400, "Bad Request: TOPIC_ID_INVALID", None), Class::TopicGone);
        assert_eq!(api(400, "Bad Request: TOPIC_DELETED", None), Class::TopicGone);
        assert_eq!(api(400, "Bad Request: TOPIC_NOT_MODIFIED", None), Class::AlreadyDone);
        for (code, d) in [(400, "Bad Request: chat not found"), (403, "Forbidden"), (409, ""), (0, ""), (418, "")] {
            assert_eq!(api(code, d, None), Class::Drop, "{code}");
        }
    }

    #[test]
    fn a_gone_text_on_another_code_is_not_gone() {
        assert_eq!(api(403, "message thread not found", None), Class::Drop);
    }
}
