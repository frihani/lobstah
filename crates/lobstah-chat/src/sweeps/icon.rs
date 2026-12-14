//! The state icon sweep. It runs inside the send thread's rest steps, so there is no timer thread.
//! A pass reads the open surfaces whose stored icon is out of date. A surface whose stored icon matches costs no call.
//! No lock is held on a call. A closed surface is never edited: the store lists open surfaces only. A failure never logs a text.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use lobstah_core::channel::icon::Icon;
use lobstah_core::channel::ids::ChannelName;
use lobstah_core::channel::typing::quiet_until;
use lobstah_delivery::{Channel, DeliveryError, IconSet};
use lobstah_tasks::{AppError, ChannelSurfaces, IconDue};

use super::Usable;

/// The quiet seconds after a transient failed edit.
const FAIL_QUIET_S: u64 = 10;

/// The pacing of one channel.
#[derive(Clone, Copy, Debug)]
pub struct IconPace {
    /// The time between two passes.
    pub period_ms: i64,
    /// The most edits one tick makes.
    pub batch_max: usize,
    /// The most rows one pass reads.
    pub rows_max: usize,
}

/// The two store calls of the sweep. Any `ChannelSurfaces` implements it.
pub trait IconStore: Send + Sync {
    /// The open surfaces whose stored icon differs from the icon their task wants, by task id, at most `limit`.
    ///
    /// # Errors
    /// Fails with [`AppError::Storage`].
    fn due(&self, channel: &ChannelName, limit: usize) -> Result<Vec<IconDue>, AppError>;
    /// Records the icon last set on the surface of a task.
    ///
    /// # Errors
    /// Fails with [`AppError::Storage`].
    fn set(&self, channel: &ChannelName, task_id: &str, icon: Icon) -> Result<(), AppError>;
}

impl<T: ChannelSurfaces> IconStore for T {
    fn due(&self, channel: &ChannelName, limit: usize) -> Result<Vec<IconDue>, AppError> {
        self.icons_due(channel, limit)
    }
    fn set(&self, channel: &ChannelName, task_id: &str, icon: Icon) -> Result<(), AppError> {
        self.set_icon(channel, task_id, icon)
    }
}

/// What the sweep does after one failed edit.
enum Verdict {
    /// The icon is set, was already set, or can never be set for this state: record it and go on.
    Settle,
    /// Stay quiet for this many seconds.
    Wait(u64),
    /// A transient failure or a refused credential: pause, and start the next pass after this task.
    Pause,
}

fn verdict(e: &DeliveryError) -> Verdict {
    match e {
        DeliveryError::Unchanged | DeliveryError::Gone | DeliveryError::Rejected(_) => Verdict::Settle,
        DeliveryError::Retry { after_ms } => Verdict::Wait(after_ms / 1000),
        DeliveryError::Down(_) | DeliveryError::Auth => Verdict::Pause,
    }
}

/// Puts the rows with a task id after `last` first, in order, then the rest.
fn rotate_after(rows: Vec<IconDue>, last: &str) -> Vec<IconDue> {
    let (after, before): (Vec<IconDue>, Vec<IconDue>) = rows.into_iter().partition(|r| r.task_id.as_str() > last);
    after.into_iter().chain(before).collect()
}

pub struct Icons {
    store: Arc<dyn IconStore>,
    channel: Arc<dyn Channel>,
    usable: Usable,
    pace: IconPace,
    next_at: AtomicI64,
    quiet_until: AtomicI64,
    /// The task whose edit failed last in a transient way. The next pass starts after it.
    last_failed: Mutex<String>,
}

impl Icons {
    #[must_use]
    pub fn new(store: Arc<dyn IconStore>, channel: Arc<dyn Channel>, usable: Usable, pace: IconPace) -> Self {
        Self {
            store,
            channel,
            usable,
            pace,
            next_at: AtomicI64::new(0),
            quiet_until: AtomicI64::new(0),
            last_failed: Mutex::new(String::new()),
        }
    }

    /// One tick: at most one store read per pass and at most `batch_max` edits. A permanent failure settles the icon.
    pub fn tick(&self, now: i64) {
        if now < self.next_at.load(Ordering::Relaxed) || now < self.quiet_until.load(Ordering::Relaxed) {
            return;
        }
        self.next_at.store(now.saturating_add(self.pace.period_ms), Ordering::Relaxed);
        let channel = self.channel.name();
        let Ok(due) = self.store.due(&channel, self.pace.rows_max) else { return };
        let last = self.last_failed.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let due = rotate_after(due, &last);
        let mut calls = 0_usize; // no-mut: counts up
        for IconDue { task_id: task, surface, icon: want, unknown } in due {
            // A place the channel cannot use is skipped.
            if !(self.usable)(&surface) {
                continue;
            }
            // A surface with an unknown icon that wants no icon is taken as plain: no call is made.
            if unknown && want == Icon::Default {
                let _ = self.store.set(&channel, &task, want);
                continue;
            }
            if calls >= self.pace.batch_max {
                break;
            }
            let result = self.channel.set_icon(&surface, want);
            // The channel has no such icon now: no call was made, so it is not counted and not stored.
            if matches!(result, Ok(IconSet::Missing)) {
                continue;
            }
            calls += 1;
            let Err(e) = result else {
                let _ = self.store.set(&channel, &task, want);
                continue;
            };
            match verdict(&e) {
                Verdict::Settle => {
                    let _ = self.store.set(&channel, &task, want);
                }
                Verdict::Wait(secs) => {
                    self.quiet_until.store(quiet_until(now, secs), Ordering::Relaxed);
                    return;
                }
                Verdict::Pause => {
                    *self.last_failed.lock().unwrap_or_else(PoisonError::into_inner) = task;
                    self.quiet_until.store(quiet_until(now, FAIL_QUIET_S), Ordering::Relaxed);
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::super::fake::{Fake, Log, at, lock};
    use super::*;

    struct Store {
        log: Log,
        due: Mutex<VecDeque<Result<Vec<IconDue>, AppError>>>,
    }

    impl IconStore for Store {
        fn due(&self, channel: &ChannelName, limit: usize) -> Result<Vec<IconDue>, AppError> {
            lock(&self.log).push(format!("icons_due {channel} {limit}"));
            lock(&self.due).pop_front().unwrap_or(Ok(Vec::new()))
        }
        fn set(&self, _: &ChannelName, task_id: &str, icon: Icon) -> Result<(), AppError> {
            lock(&self.log).push(format!("store_icon {task_id} {icon:?}"));
            Ok(())
        }
    }

    fn all(_: &SurfaceRefAlias) -> bool {
        true
    }
    type SurfaceRefAlias = lobstah_delivery::SurfaceRef;

    fn not_nine(s: &SurfaceRefAlias) -> bool {
        s.thread.as_str() != "9"
    }

    fn row(task: &str, thread: i64, icon: Icon, unknown: bool) -> IconDue {
        IconDue { task_id: task.to_owned(), surface: at(thread), icon, unknown }
    }

    fn rig(due: Vec<Result<Vec<IconDue>, AppError>>, batch_max: usize, usable: Usable) -> (Arc<Icons>, Arc<Fake>, Log) {
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake::new(&log);
        let store = Arc::new(Store { log: Arc::clone(&log), due: Mutex::new(due.into()) });
        let pace = IconPace { period_ms: 3_000, batch_max, rows_max: 50 };
        let channel = Arc::clone(&fake);
        (Arc::new(Icons::new(store, channel, usable, pace)), fake, log)
    }

    fn two() -> Vec<IconDue> {
        vec![row("a", 1, Icon::Working, false), row("b", 2, Icon::Working, false)]
    }

    #[test]
    fn a_surface_whose_stored_icon_matches_costs_no_call() {
        let (icons, _, log) = rig(vec![Ok(vec![])], 1, all);
        icons.tick(0);
        assert_eq!(*lock(&log), ["icons_due fake 50"]);
    }

    #[test]
    fn the_icon_is_stored_after_the_call_and_the_batch_is_one_edit() {
        let (icons, _, log) = rig(vec![Ok(two())], 1, all);
        icons.tick(0);
        assert_eq!(*lock(&log), ["icons_due fake 50", "set_icon 1 Working", "store_icon a Working"]);
    }

    #[test]
    fn a_pass_waits_for_its_period() {
        let (icons, _, log) = rig(vec![Ok(vec![]), Ok(vec![])], 1, all);
        icons.tick(0);
        icons.tick(2_999);
        icons.tick(3_000);
        assert_eq!(lock(&log).len(), 2);
    }

    #[test]
    fn the_plain_icon_of_an_unknown_surface_is_stored_with_no_call() {
        let (icons, _, log) =
            rig(vec![Ok(vec![row("a", 1, Icon::Default, true), row("b", 2, Icon::Done, false)])], 1, all);
        icons.tick(0);
        assert_eq!(*lock(&log), ["icons_due fake 50", "store_icon a Default", "set_icon 2 Done", "store_icon b Done"]);
    }

    #[test]
    fn a_missing_icon_is_skipped_stored_nowhere_and_not_counted() {
        let (icons, fake, log) = rig(vec![Ok(two())], 1, all);
        lock(&fake.icon).push_back(Ok(IconSet::Missing));
        icons.tick(0);
        assert_eq!(
            *lock(&log),
            ["icons_due fake 50", "set_icon 1 Working", "set_icon 2 Working", "store_icon b Working"]
        );
    }

    #[test]
    fn a_star_with_no_star_sticker_leaves_the_icon_and_stores_nothing() {
        let (icons, fake, log) = rig(vec![Ok(vec![row("a", 1, Icon::Star, false)])], 1, all);
        lock(&fake.icon).push_back(Ok(IconSet::Missing));
        icons.tick(0);
        assert_eq!(*lock(&log), ["icons_due fake 50", "set_icon 1 Star"]);
    }

    #[test]
    fn a_permanent_failure_settles_the_icon() {
        let (icons, fake, log) = rig(vec![Ok(two())], 2, all);
        lock(&fake.icon).extend([Err(DeliveryError::Gone), Err(DeliveryError::Unchanged)]);
        icons.tick(0);
        assert_eq!(
            lock(&log)[1..],
            ["set_icon 1 Working", "store_icon a Working", "set_icon 2 Working", "store_icon b Working"]
        );
        let (icons, fake, log) = rig(vec![Ok(two())], 1, all);
        lock(&fake.icon).push_back(Err(DeliveryError::Rejected("x".into())));
        icons.tick(0);
        assert_eq!(lock(&log)[1..], ["set_icon 1 Working", "store_icon a Working"]);
    }

    #[test]
    fn a_retry_waits_the_platform_time_and_stores_nothing() {
        let (icons, fake, log) = rig(vec![Ok(two()), Ok(vec![])], 2, all);
        lock(&fake.icon).push_back(Err(DeliveryError::Retry { after_ms: 7000 }));
        icons.tick(0);
        assert_eq!(*lock(&log), ["icons_due fake 50", "set_icon 1 Working"]);
        icons.tick(quiet_until(0, 7) - 1);
        assert_eq!(lock(&log).len(), 2);
        icons.tick(quiet_until(0, 7));
        assert_eq!(lock(&log).len(), 3);
    }

    #[test]
    fn a_transient_failure_pauses_and_the_next_pass_starts_after_that_task() {
        let (icons, fake, log) = rig(vec![Ok(two()), Ok(two())], 1, all);
        lock(&fake.icon).push_back(Err(DeliveryError::Down("x".into())));
        icons.tick(0);
        assert_eq!(*lock(&log), ["icons_due fake 50", "set_icon 1 Working"]);
        icons.tick(quiet_until(0, 10) - 1);
        assert_eq!(lock(&log).len(), 2);
        icons.tick(quiet_until(0, 10));
        assert_eq!(lock(&log)[2..], ["icons_due fake 50", "set_icon 2 Working", "store_icon b Working"]);
    }

    #[test]
    fn a_refused_credential_pauses_like_a_transient_failure() {
        let (icons, fake, log) = rig(vec![Ok(two())], 2, all);
        lock(&fake.icon).push_back(Err(DeliveryError::Auth));
        icons.tick(0);
        assert_eq!(*lock(&log), ["icons_due fake 50", "set_icon 1 Working"]);
    }

    #[test]
    fn a_place_the_channel_cannot_use_is_skipped() {
        let (icons, _, log) =
            rig(vec![Ok(vec![row("a", 9, Icon::Default, true), row("b", 9, Icon::Done, false)])], 1, not_nine);
        icons.tick(0);
        assert_eq!(*lock(&log), ["icons_due fake 50"]);
    }

    #[test]
    fn the_sweep_only_sets_icons_and_never_retitles_closes_or_reopens() {
        // The fake panics on any call but set_icon, so a pass with every outcome proves it.
        let (icons, fake, _) = rig(vec![Ok(two()), Ok(two())], 2, all);
        lock(&fake.icon).extend([Ok(IconSet::Set), Err(DeliveryError::Gone)]);
        icons.tick(0);
        icons.tick(3_000);
    }

    #[test]
    fn no_lock_is_held_across_a_call() {
        let (icons, fake, log) = rig(vec![Ok(two())], 2, all);
        let held = Arc::clone(&icons);
        assert!(fake.probe.set(Box::new(move || held.last_failed.try_lock().is_ok())).is_ok());
        icons.tick(0);
        assert_eq!(lock(&log).len(), 5);
    }

    #[test]
    fn the_rows_after_the_failed_task_come_first() {
        let ids = |rows: Vec<IconDue>| rows.into_iter().map(|r| r.task_id).collect::<Vec<_>>();
        let rows = || ["a", "b", "c", "d"].map(|t| row(t, 1, Icon::Done, false)).to_vec();
        assert_eq!(ids(rotate_after(rows(), "b")), ["c", "d", "a", "b"]);
        assert_eq!(ids(rotate_after(rows(), "d")), ["a", "b", "c", "d"]);
        assert_eq!(ids(rotate_after(rows(), "")), ["a", "b", "c", "d"]);
        assert!(rotate_after(Vec::new(), "b").is_empty());
    }
}
