//! The displayed-message mirror: flushes of one displayed assistant message are joined, and the whole message goes out once.
//!
//! The open messages live in memory. A daemon restart drops them, and the `Stop` text then covers the last one.
//! A `Stop` or a new prompt of a session drops the open messages of that session. The hook event is parsed by the caller.

use std::sync::{Mutex, PoisonError};

use lobstah_core::channel::display::{Assembler, display_key};
use lobstah_core::ids::{ClaudeSessionId, RuntimeId, TaskId};
use lobstah_tasks::{AppError, Tasks};

/// Longest session id or message id kept, in bytes. The assembler key is at most 257 bytes.
pub const MAX_ID_BYTES: usize = 128;

/// An id is usable when it is not empty, fits `MAX_ID_BYTES` and holds no NUL, the key separator.
#[must_use]
pub fn usable_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_BYTES && !id.contains('\0')
}

/// Where a whole message goes. The use case finds the task and its surface and redacts the text.
pub trait Shown {
    /// Hands one whole message over.
    ///
    /// # Errors
    /// Fails with the error of the task use case, such as no matching task.
    fn shown(
        &self,
        ids: (Option<&TaskId>, Option<&RuntimeId>),
        session: Option<&ClaudeSessionId>,
        text: &str,
        key: &str,
    ) -> Result<(), AppError>;
}

impl Shown for Tasks {
    fn shown(
        &self,
        ids: (Option<&TaskId>, Option<&RuntimeId>),
        session: Option<&ClaudeSessionId>,
        text: &str,
        key: &str,
    ) -> Result<(), AppError> {
        self.message_displayed(ids, session, text, key)
    }
}

/// One flush of a displayed message.
pub struct Flush<'a> {
    pub session: &'a str,
    pub message: &'a str,
    pub index: u64,
    pub last: bool,
    pub delta: &'a str,
}

pub struct Mirror {
    open: Mutex<Assembler>,
}

impl Default for Mirror {
    fn default() -> Self {
        Self::new()
    }
}

impl Mirror {
    #[must_use]
    pub const fn new() -> Self {
        Self { open: Mutex::new(Assembler::new()) }
    }

    /// Drops the open messages of the session when its main agent ends or starts a turn.
    pub fn turn_edge(&self, session: &str) {
        if usable_id(session) {
            self.open.lock().unwrap_or_else(PoisonError::into_inner).forget_prefix(&format!("{session}\0"));
        }
    }

    /// Takes one flush. A whole message goes to `shown` once. A flush with an unusable id is dropped.
    ///
    /// # Errors
    /// Fails with the error of `shown`.
    pub fn flush(
        &self,
        shown: &dyn Shown,
        ids: (Option<&TaskId>, Option<&RuntimeId>),
        f: &Flush<'_>,
    ) -> Result<(), AppError> {
        if !usable_id(f.session) || !usable_id(f.message) {
            return Ok(());
        }
        let session = ClaudeSessionId::parse(f.session).ok();
        let message = format!("{}\0{}", f.session, f.message);
        let whole = self.open.lock().unwrap_or_else(PoisonError::into_inner).push(&message, f.index, f.last, f.delta);
        if let Some(whole) = whole {
            let key = display_key(ids.0.map_or("", TaskId::as_str), &message);
            shown.shown(ids, session.as_ref(), lobstah_core::bang::bounded_reply(&whole), &key)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rec(Mutex<Vec<String>>, Option<AppError>);

    impl Rec {
        fn new() -> Self {
            Self(Mutex::new(Vec::new()), None)
        }
        fn seen(&self) -> Vec<String> {
            self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
        }
    }

    impl Shown for Rec {
        fn shown(
            &self,
            ids: (Option<&TaskId>, Option<&RuntimeId>),
            _: Option<&ClaudeSessionId>,
            text: &str,
            key: &str,
        ) -> Result<(), AppError> {
            let task = ids.0.map_or("-", TaskId::as_str);
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(format!("{task} {text} {}", key.replace('\0', "|")));
            self.1.clone().map_or(Ok(()), Err)
        }
    }

    fn part(m: &Mirror, rec: &Rec, s: &str, msg: &str, index: u64, last: bool, delta: &str) {
        let flush = Flush { session: s, message: msg, index, last, delta };
        assert!(m.flush(rec, (None, None), &flush).is_ok());
    }

    #[test]
    fn a_message_goes_out_once_when_it_is_whole_with_the_key_of_its_task() {
        let (m, rec) = (Mirror::new(), Rec::new());
        let task = TaskId::from_bytes([7; 16]);
        fn at(index: u64, last: bool, delta: &str) -> Flush<'_> {
            Flush { session: "s", message: "m", index, last, delta }
        }
        assert!(m.flush(&rec, (Some(&task), None), &at(0, false, "he")).is_ok());
        assert!(rec.seen().is_empty());
        assert!(m.flush(&rec, (Some(&task), None), &at(1, true, "llo")).is_ok());
        assert_eq!(
            rec.seen(),
            [format!("{} hello {}", task.as_str(), display_key(task.as_str(), "s\0m").replace('\0', "|"))]
        );
        assert!(m.flush(&rec, (Some(&task), None), &at(1, true, "llo")).is_ok());
        assert_eq!(rec.seen().len(), 1, "a repeat of the last part does not send it again");
    }

    #[test]
    fn a_stop_or_a_prompt_of_a_session_drops_its_open_messages() {
        let (m, rec) = (Mirror::new(), Rec::new());
        part(&m, &rec, "sa", "m", 0, false, "x");
        part(&m, &rec, "sb", "m", 0, false, "x");
        m.turn_edge("sa");
        part(&m, &rec, "sa", "m", 1, true, "x");
        assert!(rec.seen().is_empty());
        part(&m, &rec, "sb", "m", 1, true, "x");
        assert_eq!(rec.seen().len(), 1);
        assert!(rec.seen()[0].contains(" xx "));
    }

    #[test]
    fn an_error_of_the_use_case_comes_back() {
        // no-mut: the scripted error is set before use
        let (m, mut rec) = (Mirror::new(), Rec::new());
        rec.1 = Some(AppError::NotFound);
        let flush = Flush { session: "s", message: "m", index: 0, last: true, delta: "x" };
        assert_eq!(m.flush(&rec, (None, None), &flush), Err(AppError::NotFound));
    }

    #[test]
    fn an_over_long_session_id_is_ignored() {
        let m = Mirror::new();
        let long = "s".repeat(MAX_ID_BYTES + 1);
        assert!(!usable_id(&long));
        let key = format!("{long}\0m");
        m.open.lock().unwrap_or_else(PoisonError::into_inner).push(&key, 0, false, "x");
        m.turn_edge(&long);
        let again = m.open.lock().unwrap_or_else(PoisonError::into_inner).push(&key, 1, true, "y");
        assert_eq!(again, Some("xy".into()));
    }

    #[test]
    fn a_flush_with_an_over_long_session_id_is_never_stored() {
        let (m, rec) = (Mirror::new(), Rec::new());
        let long = "s".repeat(MAX_ID_BYTES + 1);
        assert!(!usable_id(&long));
        part(&m, &rec, &long, "m", 0, false, "x");
        m.turn_edge(&long);
        part(&m, &rec, &long, "m", 1, true, "y");
        assert!(rec.seen().is_empty(), "an unusable session is never stored, so nothing is whole");
    }

    #[test]
    fn an_over_long_message_id_is_ignored() {
        assert!(!usable_id(&"m".repeat(MAX_ID_BYTES + 1)));
        assert!(!usable_id(""));
    }

    #[test]
    fn an_id_with_nul_is_ignored() {
        assert!(!usable_id("a\0b"));
        assert!(!usable_id("\0"));
    }

    #[test]
    fn an_id_of_exactly_128_bytes_is_accepted() {
        let (m, rec) = (Mirror::new(), Rec::new());
        let id = "i".repeat(MAX_ID_BYTES);
        assert!(usable_id(&id));
        part(&m, &rec, &id, &id, 0, true, "x");
        assert_eq!(rec.seen().len(), 1);
    }
}
