//! The cards of every enabled channel behind one `Cards`. The first answer from any channel wins.
//!
//! A permission, question or plan card opens on each channel. The hook waits on the first id, and its outcome reads every sibling id.
//! Interaction ids are unique across channels, and each channel reads only its own rows.

use std::sync::{Arc, Mutex, PoisonError};

use lobstah_core::ids::TaskId;
use lobstah_tasks::{Opened, Outcome};

use crate::fanout::Cards;

pub struct Multi {
    all: Vec<Arc<dyn Cards>>,
    /// The first id of a card, with the ids of the same card on the other channels.
    siblings: Mutex<Vec<(i64, Vec<i64>)>>,
}

impl Multi {
    /// One `Cards` for the list. A list of one is that one, so one channel behaves as it did.
    #[must_use]
    pub fn join(list: Vec<Arc<dyn Cards>>) -> Option<Arc<dyn Cards>> {
        match list.len() {
            0 => None,
            1 => list.into_iter().next(),
            _ => Some(Arc::new(Self { all: list, siblings: Mutex::new(Vec::new()) })),
        }
    }

    fn ids_of(&self, id: i64) -> Vec<i64> {
        let known = self.siblings.lock().unwrap_or_else(PoisonError::into_inner);
        let more = known.iter().find(|(first, _)| *first == id).map(|(_, rest)| rest.clone()).unwrap_or_default();
        std::iter::once(id).chain(more).collect()
    }

    fn forget(&self, id: i64) {
        self.siblings.lock().unwrap_or_else(PoisonError::into_inner).retain(|(first, _)| *first != id);
    }
}

impl Multi {
    /// Opens the card on each channel. The hook waits on the first id, and its outcome reads every sibling id.
    fn open_each(&self, open: impl Fn(&dyn Cards) -> Option<Opened>) -> Option<Opened> {
        let opened: Vec<Opened> = self.all.iter().filter_map(|c| open(c.as_ref())).collect();
        let first = opened.first()?.id;
        let wait_ms = opened.iter().map(|o| o.wait_ms).max().unwrap_or(0);
        let rest: Vec<i64> = opened.iter().skip(1).map(|o| o.id).collect();
        if !rest.is_empty() {
            self.siblings.lock().unwrap_or_else(PoisonError::into_inner).push((first, rest));
        }
        Some(Opened { id: first, wait_ms })
    }
}

impl Cards for Multi {
    fn permission_requested(&self, id: &TaskId, session: &str, tool: &str, detail: &str) -> Option<Opened> {
        self.open_each(|c| c.permission_requested(id, session, tool, detail))
    }

    fn question_requested(
        &self,
        id: &TaskId,
        session: &str,
        question: &str,
        options: &[(String, String)],
    ) -> Option<Opened> {
        self.open_each(|c| c.question_requested(id, session, question, options))
    }

    fn plan_requested(&self, id: &TaskId, session: &str, path: &str, plan: &str) -> Option<Opened> {
        self.open_each(|c| c.plan_requested(id, session, path, plan))
    }

    fn plan_at_terminal(&self, id: &TaskId, session: &str) {
        self.all.iter().for_each(|c| c.plan_at_terminal(id, session));
    }

    fn question_at_terminal(&self, id: &TaskId, session: &str, question: &str) {
        self.all.iter().for_each(|c| c.question_at_terminal(id, session, question));
    }

    fn permission_at_terminal(&self, id: &TaskId, session: &str, tool: &str, detail: &str) {
        self.all.iter().for_each(|c| c.permission_at_terminal(id, session, tool, detail));
    }

    fn presence_window_s(&self) -> i64 {
        self.all.iter().map(|c| c.presence_window_s()).max().unwrap_or(0)
    }

    fn pending_card(&self, id: i64) -> Option<(TaskId, String, i64)> {
        self.all.iter().find_map(|c| c.pending_card(id))
    }

    fn hand_over(&self, id: i64, now_ms: i64) -> bool {
        self.all.iter().any(|c| c.hand_over(id, now_ms))
    }

    fn interaction_outcome(&self, id: i64) -> Outcome {
        let mut pending = false; // no-mut: set when any card still waits
        for each in self.ids_of(id) {
            for cards in &self.all {
                match cards.interaction_outcome(each) {
                    Outcome::NoDecision => {}
                    Outcome::Pending => pending = true,
                    decided => {
                        self.forget(id);
                        return decided;
                    }
                }
            }
        }
        if pending {
            return Outcome::Pending;
        }
        self.forget(id);
        Outcome::NoDecision
    }
}
