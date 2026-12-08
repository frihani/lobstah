//! Active hand-over (SPEC 27): a card waits for a tap and the owner types at the terminal, so the card ends.
//! The hook polls `interaction.outcome` twice a second. The check runs there, at most once a second per card.

use super::*;
use lobstah_core::telegram::handover::hand_over;
use std::sync::Mutex;

/// The most cards the limiter remembers. The oldest entry is dropped first.
const CAP: usize = 64;

/// Card id and the second of its last check.
static CHECKED: Mutex<Vec<(i64, i64)>> = Mutex::new(Vec::new());

/// True when card `id` was not checked in second `now_s`. It records the check.
fn due(seen: &mut Vec<(i64, i64)>, id: i64, now_s: i64) -> bool {
    if let Some(entry) = seen.iter_mut().find(|e| e.0 == id) {
        if entry.1 == now_s {
            return false;
        }
        entry.1 = now_s;
        return true;
    }
    if seen.len() >= CAP {
        seen.remove(0);
    }
    seen.push((id, now_s));
    true
}

/// Hands a pending card over when someone is active at the terminal. No lock is held over the tmux call.
/// The window is zero while presence routing is off, so nothing is read. A failure leaves the card as it is.
pub(super) fn check(tasks: &Tasks, id: i64) {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let Some(now_ms) = since.ok().and_then(|d| i64::try_from(d.as_millis()).ok()) else { return };
    let now_s = now_ms / 1000;
    let Some((task, session, created_ms)) = tasks.pending_card(id) else { return };
    let (Ok(task), Ok(session)) = (TaskId::parse(task.as_str()), ClaudeSessionId::parse(&session)) else { return };
    let Some((name, window)) = tasks.presence_target(Some(&task), None, &session) else { return };
    // no-mut: the guard is written through
    let fresh = CHECKED.lock().is_ok_and(|mut seen| due(&mut seen, id, now_s));
    if !fresh {
        return;
    }
    let socket = crate::daemon::Settings::resolve(|key| std::env::var(key).ok()).tmux_socket;
    let activity = lobstah_tmux::client_activity("tmux", &socket, &name);
    if hand_over(created_ms / 1000, activity, now_s, window) {
        let _ = tasks.hand_over_card(id, now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_check_per_second_per_card() {
        // no-mut: the limiter state changes
        let mut seen = Vec::new();
        assert!(due(&mut seen, 1, 10));
        assert!(!due(&mut seen, 1, 10));
        assert!(due(&mut seen, 2, 10));
        assert!(due(&mut seen, 1, 11));
    }

    #[test]
    fn the_oldest_entry_is_dropped_at_the_cap() {
        // no-mut: the limiter state changes
        let mut seen = Vec::new();
        for id in 0..65 {
            assert!(due(&mut seen, id, 5));
        }
        assert_eq!(seen.len(), CAP);
        assert!(due(&mut seen, 0, 5));
    }
}
