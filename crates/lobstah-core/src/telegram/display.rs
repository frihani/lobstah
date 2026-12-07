//! Displayed assistant messages: flush assembly, the event key and the dedup mark (`no_std`).
//!
//! Claude shows one message as several flushes of `delta` text. A flush has an index and a `final` flag.
//! Flushes can arrive in any order, so a message is complete when every index up to the final one is present.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Most messages held while they wait for a flush. The oldest one is dropped past this.
///
/// Worst case memory: text of `ASSEMBLY_CAP` messages of `REPLY_MAX_BYTES` bytes, 64 x 65536 = 4194304 bytes.
/// Keys add at most 64 open + 64 order + 64 done keys of at most 257 bytes each (two 128 byte ids and a NUL),
/// 192 x 257 = 49344 bytes. The caller must cap the ids.
pub const ASSEMBLY_CAP: usize = 64;

/// Most stored flushes of one open message. A push past this drops the message.
pub const MAX_PARTS: usize = 512;

/// Highest flush index kept. A flush with a higher index is ignored.
pub const MAX_INDEX: u64 = 4096;

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The flushes of one message.
#[derive(Default)]
struct Parts {
    parts: BTreeMap<u64, String>,
    last: Option<u64>,
    bytes: usize,
}

impl Parts {
    fn text(&self) -> Option<String> {
        let last = self.last?;
        // Distinct indexes, the count is `last + 1` and the highest is `last`: so they are exactly 0..=last.
        let whole =
            u64::try_from(self.parts.len()).ok() == last.checked_add(1) && self.parts.keys().next_back() == Some(&last);
        whole.then(|| self.parts.values().map(String::as_str).collect())
    }
}

/// Collects flushes by message and gives the text once a message is complete.
#[derive(Default)]
pub struct Assembler {
    open: BTreeMap<String, Parts>,
    order: Vec<String>,
    done: Vec<String>,
}

impl Assembler {
    #[must_use]
    pub const fn new() -> Self {
        Self { open: BTreeMap::new(), order: Vec::new(), done: Vec::new() }
    }

    fn forget(&mut self, key: &str) {
        self.open.remove(key);
        self.order.retain(|k| k != key);
    }

    /// Adds one flush of message `key`. A repeated index keeps the first text.
    /// Returns the whole text when this flush completes the message, and forgets the message.
    ///
    /// A flush of a message completed among the last `ASSEMBLY_CAP` ones is ignored. So is an index above `MAX_INDEX`.
    /// A flush that would pass `REPLY_MAX_BYTES` bytes or `MAX_PARTS` flushes drops the whole message.
    /// Later flushes of that id start a fresh entry, which only completes if index 0 arrives again.
    pub fn push(&mut self, key: &str, index: u64, is_final: bool, delta: &str) -> Option<String> {
        if index > MAX_INDEX || self.done.iter().any(|k| k == key) {
            return None;
        }
        if !self.open.contains_key(key) {
            self.order.push(key.into());
            if self.order.len() > ASSEMBLY_CAP {
                let oldest = self.order.remove(0);
                self.open.remove(&oldest);
            }
        }
        let parts = self.open.entry(key.into()).or_default();
        if !parts.parts.contains_key(&index) {
            let bytes = parts.bytes.saturating_add(delta.len());
            if bytes > crate::bang::REPLY_MAX_BYTES || parts.parts.len() >= MAX_PARTS {
                self.forget(key);
                return None;
            }
            parts.bytes = bytes;
            parts.parts.insert(index, delta.into());
        }
        if is_final {
            parts.last = Some(index);
        }
        let text = parts.text()?;
        self.forget(key);
        self.done.push(key.into());
        if self.done.len() > ASSEMBLY_CAP {
            self.done.remove(0);
        }
        Some(text)
    }

    /// Drops the open messages whose key starts with `prefix`: a turn of that session ended or started.
    /// Their text is lost, and the `Stop` text covers the last one.
    pub fn forget_prefix(&mut self, prefix: &str) {
        self.open.retain(|k, _| !k.starts_with(prefix));
        self.order.retain(|k| !k.starts_with(prefix));
    }
}

/// The outbox key of one displayed message. It holds the task id and a hash of the message id, never text.
/// Pass the session id inside `message_id`, so two tasks with no task id cannot share a key.
#[must_use]
pub fn display_key(task: &str, message_id: &str) -> String {
    format!("display:{task}:{:016x}", fnv(message_id.as_bytes()))
}

/// The mark of a shown text: a stable hash of the text without edge whitespace, with CRLF and CR read as LF.
#[must_use]
pub fn text_mark(text: &str) -> u64 {
    fnv(text.trim().replace("\r\n", "\n").replace('\r', "\n").as_bytes())
}

/// True when `Stop` carries the text that was already shown: the final text must not be sent twice.
#[must_use]
pub fn already_shown(mark: Option<u64>, final_text: &str) -> bool {
    mark.is_some_and(|m| m == text_mark(final_text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_completes_when_every_index_up_to_the_final_one_is_in() {
        // no-mut: the test pushes flushes
        let mut a = Assembler::new();
        assert_eq!(a.push("m", 0, false, "one "), None);
        assert_eq!(a.push("m", 2, true, ""), None);
        assert_eq!(a.push("m", 1, false, "two"), Some("one two".into()));
        assert_eq!(a.push("m", 1, false, "two"), None);
    }

    #[test]
    fn one_flush_with_index_zero_and_final_is_a_whole_message() {
        // no-mut: the test pushes a flush
        let mut a = Assembler::new();
        assert_eq!(a.push("m", 0, true, "all"), Some("all".into()));
    }

    #[test]
    fn a_repeated_index_keeps_the_first_text() {
        // no-mut: the test pushes flushes
        let mut a = Assembler::new();
        a.push("m", 0, false, "a");
        a.push("m", 0, false, "b");
        assert_eq!(a.push("m", 1, true, "c"), Some("ac".into()));
    }

    #[test]
    fn the_oldest_open_message_goes_past_the_cap() {
        // no-mut: the test pushes flushes
        let mut a = Assembler::new();
        for n in 0..=ASSEMBLY_CAP {
            a.push(&format!("k{n}"), 0, false, "x");
        }
        assert_eq!(a.open.len(), ASSEMBLY_CAP);
        assert_eq!(a.push("k0", 0, true, "y"), Some("y".into()));
    }

    #[test]
    fn the_bytes_cap_drops_the_message() {
        // no-mut: the test pushes flushes
        let mut a = Assembler::new();
        let big = "x".repeat(crate::bang::REPLY_MAX_BYTES);
        assert_eq!(a.push("m", 0, false, &big), None);
        assert_eq!(a.push("m", 1, false, "y"), None);
        assert!(!a.open.contains_key("m") && a.order.is_empty());
        assert_eq!(a.push("m", 1, true, "z"), None);
    }

    #[test]
    fn the_flush_count_cap_drops_the_message() {
        // no-mut: the test pushes flushes
        let mut a = Assembler::new();
        for n in 0..MAX_PARTS as u64 {
            a.push("m", n + 1, false, "");
        }
        assert_eq!(a.open["m"].parts.len(), MAX_PARTS);
        assert_eq!(a.push("m", 0, false, ""), None);
        assert!(!a.open.contains_key("m") && a.order.is_empty());
    }

    #[test]
    fn an_index_above_the_cap_is_ignored() {
        // no-mut: the test pushes flushes
        let mut a = Assembler::new();
        assert_eq!(a.push("m", MAX_INDEX + 1, true, "x"), None);
        assert!(a.open.is_empty() && a.order.is_empty());
    }

    #[test]
    fn a_repeat_of_a_completed_message_is_ignored() {
        // no-mut: the test pushes flushes
        let mut a = Assembler::new();
        assert_eq!(a.push("m", 0, true, "all"), Some("all".into()));
        assert_eq!(a.push("m", 0, true, "all"), None);
        for n in 0..ASSEMBLY_CAP {
            a.push(&format!("k{n}"), 0, true, "x");
        }
        assert!(a.done.len() <= ASSEMBLY_CAP);
        assert_eq!(a.push("m", 0, true, "all"), Some("all".into()));
    }

    #[test]
    fn an_incomplete_message_of_turn_one_cannot_finish_with_turn_two_flushes() {
        // no-mut: the test pushes flushes
        let mut a = Assembler::new();
        a.push("s1\0m", 0, false, "one ");
        a.push("s2\0m", 0, false, "other");
        a.forget_prefix("s1\0");
        assert_eq!(a.push("s1\0m", 1, true, "two"), None);
        assert_eq!(a.push("s2\0m", 1, true, "!"), Some("other!".into()));
    }

    #[test]
    fn a_crlf_text_has_the_mark_of_the_lf_text() {
        assert_eq!(text_mark("a\nb"), text_mark(" a\r\nb\n"));
        assert_eq!(text_mark("a\nb"), text_mark("a\rb"));
        assert_ne!(text_mark("a\nb"), text_mark("a\nc"));
    }

    #[test]
    fn dedup_skips_the_same_text_and_keeps_a_different_one() {
        let mark = Some(text_mark("B\n"));
        assert!(already_shown(mark, " B"));
        assert!(!already_shown(mark, "C"));
        assert!(!already_shown(None, "B"));
    }

    #[test]
    fn the_key_has_the_task_and_no_message_text() {
        let key = display_key("t1", "secret-id");
        assert!(key.starts_with("display:t1:"));
        assert!(!key.contains("secret"));
        assert_ne!(key, display_key("t1", "other"));
    }
}
