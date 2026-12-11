//! Reminder, sweep, text and card-seam tests of `Fanout`.

use super::*;

#[test]
fn reminder_stuck_needs_a_surface_then_queues_an_alert_and_marks() {
    let r = rig(&["alpha"]);
    assert!(!r.fan.reminder_stuck(&id(), "r1", "nudge"));
    assert!(r.stores[0].calls().is_empty() && r.marks.marked.lock().is_ok_and(|m| m.is_empty()));
    r.stores[0].surface.store(true, Ordering::SeqCst);
    assert!(r.fan.reminder_stuck(&id(), "r1", "nudge"));
    assert_eq!(r.stores[0].calls(), [enq("alpha", "message", &["nudge"], None, true)]);
    assert_eq!(r.marks.marked.lock().map(|m| m.clone()).unwrap_or_default(), ["r1"]);
}

#[test]
fn reminder_stuck_is_false_when_the_write_fails_and_logs_a_missed_mark() {
    let r = rig(&["alpha"]);
    r.stores[0].surface.store(true, Ordering::SeqCst);
    r.stores[0].fail.store(true, Ordering::SeqCst);
    assert!(!r.fan.reminder_stuck(&id(), "r1", "nudge"));
    assert!(r.marks.marked.lock().is_ok_and(|m| m.is_empty()));
    r.stores[0].fail.store(false, Ordering::SeqCst);
    r.marks.mark_ok.store(false, Ordering::SeqCst);
    assert!(r.fan.reminder_stuck(&id(), "r1", "nudge"));
    assert_eq!(r.log()[1], format!("alpha: the nudge of task {} was queued but not marked", id()));
}

fn finished(task: &str, lifecycle: &str) -> Finished {
    Finished {
        task_id: task.to_owned(),
        title: "Old".to_owned(),
        lifecycle: lifecycle.to_owned(),
        finished_at: "2020-01-01T00:00:00Z".to_owned(),
    }
}

#[test]
fn the_sweep_closes_due_surfaces_and_counts_the_queued_ones() {
    let r = rig(&["alpha", "beta"]);
    let t = id().as_str().to_owned();
    // no-mut: the lock guard is written through
    if let Ok(mut f) = r.marks.found.lock() {
        *f = Some(vec![finished(&t, "ARCHIVED"), finished("not-an-id", "DONE")]);
    }
    assert_eq!(r.fan.sweep_finished_topics(2_000_000_000), 2);
    assert_eq!(r.stores[0].calls(), [enq("alpha", "topic_archived", &["Old"], None, false)]);
    assert_eq!(r.stores[1].calls(), [enq("beta", "topic_archived", &["Old"], None, false)]);
}

#[test]
fn the_sweep_reports_a_failed_read_and_stays_off_at_zero() {
    let r = rig(&["alpha"]);
    assert_eq!(r.fan.sweep_finished_topics(2_000_000_000), 0);
    assert_eq!(r.log(), ["alpha: the spot sweep could not read the spots"]);
    let off = rig(&["alpha"]);
    let fan = Fanout::new(Vec::new(), None, Arc::clone(&off.marks) as Arc<dyn Reminders>, || 0);
    assert_eq!(fan.sweep_finished_topics(1), 0);
}

#[test]
fn queue_text_refuses_unless_the_channel_allows_it() {
    let r = rig(&["alpha"]);
    assert!(r.fan.queue_text(&id(), "hi", true));
    assert_eq!(r.stores[0].calls(), [enq("alpha", "message", &["hi"], None, true)]);
    r.stores[0].fail.store(true, Ordering::SeqCst);
    assert!(!r.fan.queue_text(&id(), "hi", false));
}

struct OneCard;

impl Cards for OneCard {
    fn permission_requested(&self, _: &TaskId, _: &str, _: &str, _: &str) -> Option<Opened> {
        Some(Opened { id: 5, wait_ms: 9 })
    }
    fn presence_window_s(&self) -> i64 {
        30
    }
    fn interaction_outcome(&self, _: i64) -> Outcome {
        Outcome::Allow
    }
}

#[test]
fn card_methods_go_to_the_card_seam_and_default_without_it() {
    let bare = rig(&["alpha"]);
    assert_eq!(bare.fan.permission_requested(&id(), "s", "t", "d"), None);
    assert_eq!(bare.fan.presence_window_s(), 0);
    assert_eq!(bare.fan.interaction_outcome(1), Outcome::NoDecision);
    assert!(!bare.fan.hand_over(1, 2));
    let r = rig_with(&["alpha"], Some(Arc::new(OneCard)));
    assert_eq!(r.fan.permission_requested(&id(), "s", "t", "d"), Some(Opened { id: 5, wait_ms: 9 }));
    assert_eq!(r.fan.presence_window_s(), 30);
    assert_eq!(r.fan.interaction_outcome(1), Outcome::Allow);
}
