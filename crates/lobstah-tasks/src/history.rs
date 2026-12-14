//! The recent turns of a task, for the picker preview, and the text of its live pane.

use crate::errors::AppError;
use crate::tasks::Tasks;
use crate::turns::TurnRow;

/// Turns returned when the caller gives no limit.
pub const HISTORY_DEFAULT_LIMIT: usize = 40;
/// Most turns one call returns.
pub const HISTORY_MAX_LIMIT: usize = 200;
/// Byte budget of the returned turns. It keeps the reply under the frame limit.
pub const HISTORY_BUDGET_BYTES: usize = 512 << 10;
/// Scrollback lines read from a live pane.
pub const PANE_LINES: u32 = 300;

/// What `Tasks::history` returns. `turns` run oldest first.
#[derive(Debug)]
pub struct History {
    pub turns: Vec<TurnRow>,
    /// Older turns exist that did not fit the limit or the byte budget.
    pub truncated: bool,
    /// The visible text of the live pane. `None` when asked not to read it or when the session is not alive.
    pub pane: Option<String>,
}

/// Keeps the newest turns that fit `limit` and the byte budget. Input and output run oldest first.
/// A limit of 0 means the default. The newest turn is always kept.
#[must_use]
pub fn recent_turns(all: Vec<TurnRow>, limit: usize) -> (Vec<TurnRow>, bool) {
    let limit = if limit == 0 { HISTORY_DEFAULT_LIMIT } else { limit.min(HISTORY_MAX_LIMIT) };
    let mut cut = all.len() > limit; // no-mut: set when the budget cuts too
    let mut used = 0_usize; // no-mut: sums the kept sizes
    let mut kept: Vec<TurnRow> = Vec::new(); // no-mut: filled newest first, then reversed
    for row in all.into_iter().rev().take(limit) {
        let size = row.prompt.len() + row.reply.len() + 64;
        if used + size > HISTORY_BUDGET_BYTES && !kept.is_empty() {
            cut = true;
            break;
        }
        used += size;
        kept.push(row);
    }
    kept.reverse();
    (kept, cut)
}

impl Tasks {
    /// The recent turns of the task, and with `with_pane` the live pane text. This only reads.
    ///
    /// The pane is read only for a task whose session is alive. A failed read gives no pane, not an error.
    ///
    /// # Errors
    ///
    /// Fails with the selector error ([`AppError::NotFound`], [`AppError::Ambiguous`], [`AppError::InvalidInput`])
    /// or [`AppError::Storage`].
    pub fn history(&self, selector: &str, limit: usize, with_pane: bool) -> Result<History, AppError> {
        let task = self.get_task(selector)?;
        let (turns, truncated) = recent_turns(self.store.turns(&task.id)?, limit);
        let alive = with_pane && self.session_alive(&task);
        let pane = if alive { self.tmux.capture_pane(&task.tmux_session, PANE_LINES).ok().flatten() } else { None };
        Ok(History { turns, truncated, pane })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::turns::TurnState;

    fn row(id: i64, bytes: usize) -> TurnRow {
        TurnRow {
            id,
            state: TurnState::Completed,
            prompt: String::new(),
            reply: "x".repeat(bytes),
            started_at: String::new(),
            ended_at: None,
        }
    }

    fn ids(rows: &[TurnRow]) -> Vec<i64> {
        rows.iter().map(|r| r.id).collect()
    }

    #[test]
    fn the_limit_keeps_the_newest_oldest_first() {
        let (kept, cut) = recent_turns((1..=5).map(|i| row(i, 1)).collect(), 3);
        assert_eq!((ids(&kept), cut), (vec![3, 4, 5], true));
        let (kept, cut) = recent_turns((1..=3).map(|i| row(i, 1)).collect(), 3);
        assert_eq!((ids(&kept), cut), (vec![1, 2, 3], false));
    }

    #[test]
    fn zero_is_the_default_and_the_max_caps() {
        let rows = |n| (1..=n).map(|i| row(i, 1)).collect::<Vec<_>>();
        assert_eq!(recent_turns(rows(50), 0).0.len(), HISTORY_DEFAULT_LIMIT);
        assert_eq!(recent_turns(rows(250), 1000).0.len(), HISTORY_MAX_LIMIT);
    }

    #[test]
    fn the_byte_budget_cuts_old_turns_but_keeps_the_newest() {
        let big = HISTORY_BUDGET_BYTES / 2;
        let (kept, cut) = recent_turns(vec![row(1, big), row(2, big), row(3, big)], 10);
        assert_eq!((ids(&kept), cut), (vec![3], true));
        let (kept, cut) = recent_turns(vec![row(1, 1), row(2, HISTORY_BUDGET_BYTES * 2)], 10);
        assert_eq!((ids(&kept), cut), (vec![2], true));
    }
}
