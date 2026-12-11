//! The fake store: an outbox and surfaces in memory, with switches that make a read, a mark or a save fail.

use std::cell::{Cell, RefCell};

use lobstah_core::channel::Phase;
use lobstah_delivery::MessageRef;
use lobstah_tasks::SurfaceRow;

use crate::sender::{CardSend, OutRow, OutboxStore, StoreFault, SurfaceStore};

pub(super) struct Queued {
    pub(super) row: OutRow,
    pub(super) next_try: i64,
    pub(super) sent: bool,
}

#[derive(Default)]
pub(super) struct Store {
    pub(super) rows: RefCell<Vec<Queued>>,
    pub(super) surfaces: RefCell<Vec<(String, SurfaceRow)>>,
    pub(super) titles: RefCell<Vec<(String, String)>>,
    pub(super) cards: RefCell<Vec<(i64, CardSend)>>,
    pub(super) card_msgs: RefCell<Vec<(i64, MessageRef)>>,
    pub(super) mark_failures: Cell<u32>,
    pub(super) read_failures: Cell<u32>,
    /// Every `save_surface` fails while it is set.
    pub(super) fail_saves: Cell<bool>,
}

impl Store {
    pub(super) fn card_msgs_len(&self) -> usize {
        self.card_msgs.borrow().len()
    }

    pub(super) fn surface_of(&self, task: &str) -> Option<SurfaceRow> {
        self.surfaces.borrow().iter().find(|(t, _)| t == task).map(|(_, s)| s.clone())
    }
}

impl OutboxStore for Store {
    fn heads_due(&self, now: i64) -> Result<Vec<OutRow>, StoreFault> {
        if self.read_failures.get() > 0 {
            self.read_failures.set(self.read_failures.get() - 1);
            return Err(StoreFault);
        }
        let rows = self.rows.borrow();
        let queued: Vec<&Queued> = rows.iter().filter(|q| !q.sent).collect();
        let heads =
            queued.iter().filter(|q| !queued.iter().any(|o| o.row.task_id == q.row.task_id && o.row.id < q.row.id));
        Ok(heads.filter(|q| q.next_try <= now).map(|q| q.row.clone()).collect())
    }
    fn next_due(&self) -> Result<Option<i64>, StoreFault> {
        let due = self.heads_due(i64::MAX)?;
        let rows = self.rows.borrow();
        Ok(due.iter().filter_map(|d| rows.iter().find(|q| q.row.id == d.id).map(|q| q.next_try)).min())
    }
    fn mark_sent(&self, id: i64) -> Result<(), StoreFault> {
        if self.mark_failures.get() > 0 {
            self.mark_failures.set(self.mark_failures.get() - 1);
            return Err(StoreFault);
        }
        self.rows.borrow_mut().iter_mut().filter(|q| q.row.id == id).for_each(|q| q.sent = true);
        Ok(())
    }
    fn retry_later(&self, id: i64, attempts: u32, next: i64) -> Result<(), StoreFault> {
        for q in self.rows.borrow_mut().iter_mut().filter(|q| q.row.id == id) {
            q.row.attempts = attempts;
            q.next_try = next;
        }
        Ok(())
    }
    fn drop_row(&self, id: i64) -> Result<(), StoreFault> {
        self.rows.borrow_mut().retain(|q| q.row.id != id);
        Ok(())
    }
    fn drop_group(&self, task: &str, group: i64) -> Result<(), StoreFault> {
        self.rows.borrow_mut().retain(|q| !(q.row.task_id == task && q.row.group_id == group));
        Ok(())
    }
    fn set_step(&self, id: i64, step: u32) -> Result<(), StoreFault> {
        self.rows.borrow_mut().iter_mut().filter(|q| q.row.id == id).for_each(|q| q.row.step = step);
        Ok(())
    }
    fn card_of(&self, row_id: i64) -> Result<Option<CardSend>, StoreFault> {
        Ok(self.cards.borrow().iter().find(|(id, _)| *id == row_id).map(|(_, c)| c.clone()))
    }
    fn card_sent(&self, card_id: i64, message: &MessageRef) -> Result<(), StoreFault> {
        self.card_msgs.borrow_mut().push((card_id, message.clone()));
        Ok(())
    }
}

impl SurfaceStore for Store {
    fn surface(&self, task: &str) -> Result<Option<SurfaceRow>, StoreFault> {
        Ok(self.surface_of(task))
    }
    fn save_surface(&self, task: &str, row: &SurfaceRow) -> Result<(), StoreFault> {
        if self.fail_saves.get() {
            return Err(StoreFault);
        }
        self.surfaces.borrow_mut().retain(|(t, _)| t != task);
        self.surfaces.borrow_mut().push((task.to_owned(), row.clone()));
        Ok(())
    }
    fn set_title(&self, task: &str, title: &str) -> Result<(), StoreFault> {
        let mut all = self.surfaces.borrow_mut(); // no-mut: edits the stored row
        all.iter_mut().filter(|(t, _)| t == task).for_each(|(_, s)| title.clone_into(&mut s.title));
        Ok(())
    }
    fn set_closed(&self, task: &str, closed: bool) -> Result<(), StoreFault> {
        let mut all = self.surfaces.borrow_mut(); // no-mut: edits the stored row
        all.iter_mut().filter(|(t, _)| t == task).for_each(|(_, s)| s.closed = closed);
        Ok(())
    }
    fn set_recreate_ok_at(&self, task: &str, at_ms: i64) -> Result<(), StoreFault> {
        let mut all = self.surfaces.borrow_mut(); // no-mut: edits the stored row
        all.iter_mut().filter(|(t, _)| t == task).for_each(|(_, s)| s.recreate_ok_at = at_ms);
        Ok(())
    }
    fn task_title(&self, task: &str) -> Result<Option<(String, Phase)>, StoreFault> {
        Ok(self.titles.borrow().iter().find(|(t, _)| t == task).map(|(_, n)| (n.clone(), Phase::Active)))
    }
}
