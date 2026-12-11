//! In-memory guards of the send loop. They do not read the database, so a store that fails a write cannot defeat them.
//!
//! 1. Store-fault backoff: the wait after a store fault is the base, then doubles per fault in a row up to `BACKOFF_CAP`.
//!    A fully successful row resets it.
//! 2. Create limiter: a surface that was made but not saved blocks another create for the task for `RECREATE_GAP_MS`.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use super::{BACKOFF_CAP, MAX_AGE_MS, OutRow, RECREATE_GAP_MS, RowKind};

/// The wait after the `streak`-th store fault in a row: `base`, `2 * base`, `4 * base` up to the cap.
#[must_use]
pub(super) fn fault_wait(base: Duration, streak: u32) -> Duration {
    let shift = streak.saturating_sub(1).min(16);
    base.saturating_mul(1 << shift).min(BACKOFF_CAP)
}

/// Whether a row is dropped for its age. Only plain mirrored text waits at most `MAX_AGE_MS`.
/// Alerts, surface rows and farewell rows stay until sent or dropped for another reason.
#[must_use]
pub(super) fn too_old(kind: RowKind, alert: bool, age_ms: i64) -> bool {
    matches!(kind, RowKind::Message) && !alert && age_ms > MAX_AGE_MS
}

/// The memory of one send loop. Build it with `LoopState::default()`.
#[derive(Default)]
pub struct LoopState {
    streak: Cell<u32>,
    /// The task and the time of each create that is not saved yet.
    made: RefCell<Vec<(String, i64)>>,
}

impl LoopState {
    /// Counts one store fault and returns the wait for it.
    pub(super) fn next_wait(&self, base: Duration) -> Duration {
        self.streak.set(self.streak.get().saturating_add(1));
        fault_wait(base, self.streak.get())
    }

    pub(super) fn reset_waits(&self) {
        self.streak.set(0);
    }

    /// Whether the task may get a new surface now. It drops the entries older than the gap, so the list stays small.
    pub(super) fn may_create(&self, task: &str, now_ms: i64) -> bool {
        self.made.borrow_mut().retain(|(_, at)| now_ms.saturating_sub(*at) < RECREATE_GAP_MS);
        !self.made.borrow().iter().any(|(t, _)| t == task)
    }

    pub(super) fn note_create(&self, task: &str, now_ms: i64) {
        self.made.borrow_mut().push((task.to_owned(), now_ms));
    }

    /// The surface is saved: the database guard holds from now on.
    pub(super) fn note_saved(&self, task: &str) {
        self.made.borrow_mut().retain(|(t, _)| t != task);
    }
}

/// Ids only: "of task A" for a task row, "of thread 7" for a row with a place and no task.
pub(super) fn who(row: &OutRow) -> String {
    if !row.task_id.is_empty() {
        return format!("of task {}", row.task_id);
    }
    row.place.as_ref().map_or_else(|| "of no place".to_owned(), |p| format!("of thread {}", p.thread))
}

#[cfg(test)]
mod tests {
    use lobstah_core::channel::Phase;

    use super::*;

    #[test]
    fn the_fault_wait_doubles_from_the_base_to_sixty_seconds() {
        let secs: Vec<u64> = (1..=9).map(|n| fault_wait(Duration::from_secs(1), n).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        assert_eq!(fault_wait(Duration::from_secs(1), u32::MAX).as_secs(), 60);
    }

    #[test]
    fn a_reset_starts_the_waits_again_and_the_limiter_forgets_old_and_saved_entries() {
        let s = LoopState::default();
        let base = Duration::from_secs(1);
        assert_eq!((s.next_wait(base), s.next_wait(base)), (base, base * 2));
        s.reset_waits();
        assert_eq!(s.next_wait(base), base);
        s.note_create("A", 1000);
        assert!(!s.may_create("A", 1000 + RECREATE_GAP_MS - 1) && s.may_create("B", 1000));
        assert!(s.may_create("A", 1000 + RECREATE_GAP_MS) && s.made.borrow().is_empty());
        s.note_create("A", 1000);
        s.note_saved("A");
        assert!(s.may_create("A", 1001));
    }

    #[test]
    fn only_plain_messages_expire_by_age() {
        assert!(too_old(RowKind::Message, false, MAX_AGE_MS + 1));
        assert!(!too_old(RowKind::Message, false, MAX_AGE_MS));
        assert!(!too_old(RowKind::Message, true, MAX_AGE_MS + 1));
        assert!(!too_old(RowKind::Farewell, false, MAX_AGE_MS + 1));
        assert!(!too_old(RowKind::Surface(Phase::Done), false, MAX_AGE_MS + 1));
    }
}
