//! `reopen_with_input` checks the queue cap before it reopens the task.

use super::super::*;
use crate::Sent;
use lobstah_core::input::{QUEUE_MAX, Route};
use lobstah_core::task::Lifecycle;

fn done_task() -> (Mem, Tasks) {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    app.create_task(&input("/w/p")).unwrap();
    let id = row(&mem, 0).id;
    app.complete_task(id.as_str(), Force::Yes).unwrap();
    (mem, app)
}

fn queued(mem: &Mem) -> usize {
    let id = row(mem, 0).id;
    mem.pending_inputs(&id).unwrap()
}

#[test]
fn a_full_queue_leaves_the_task_done_and_queues_nothing() {
    let (mem, app) = done_task();
    let id = row(&mem, 0).id;
    for _ in 0..QUEUE_MAX {
        mem.queue_input(&id, "x", "telegram", "t", QUEUE_MAX).unwrap().unwrap();
    }
    let got = app.reopen_with_input(id.as_str(), "next", "telegram").unwrap();
    assert_eq!(got, Some(Sent::Refused(Route::Queue)));
    assert_eq!((row(&mem, 0).lifecycle, queued(&mem)), (Lifecycle::Done, QUEUE_MAX));
}

#[test]
fn under_the_cap_it_reopens_and_queues_one_input() {
    let (mem, app) = done_task();
    let id = row(&mem, 0).id;
    let got = app.reopen_with_input(id.as_str(), "next", "telegram").unwrap();
    assert!(matches!(got, Some(Sent::Queued { pending: 1 } | Sent::QueuedWithError { pending: 1 })));
    assert_eq!((row(&mem, 0).lifecycle, queued(&mem)), (Lifecycle::Open, 1));
    assert_eq!(app.reopen_with_input(id.as_str(), "again", "telegram").unwrap(), None);
    assert_eq!(queued(&mem), 1);
}
