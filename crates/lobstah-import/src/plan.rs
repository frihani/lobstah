//! The import plan: every task mapped or skipped, built in memory before anything is written.

use std::collections::HashSet;

use lobstah_tasks::TaskRecord;

use crate::error::ImportError;
use crate::map::{Facts, Skip, map_task, pick_runtime, pick_session};
use crate::source::Snapshot;

/// What to do with a task that cannot be imported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnInvalid {
    Abort,
    Skip,
}

#[derive(Debug)]
pub struct Plan {
    pub tasks: Vec<TaskRecord>,
    /// Task id and the reason, for each skipped task.
    pub skipped: Vec<(String, Skip)>,
}

/// Refuses when a task has a working turn while its runtime is starting or live.
///
/// # Errors
///
/// Returns [`ImportError::Working`] with the first such task id.
pub fn check_working(snap: &Snapshot) -> Result<(), ImportError> {
    match snap.tasks.iter().find(|t| t.turn == "WORKING" && matches!(t.runtime.as_str(), "STARTING" | "LIVE")) {
        Some(t) => Err(ImportError::Working(t.id.clone())),
        None => Ok(()),
    }
}

/// Maps every task. A tmux name that an earlier task already uses is a skip.
///
/// # Errors
///
/// Returns [`ImportError::Invalid`] for the first invalid task when `on_invalid` is [`OnInvalid::Abort`].
pub fn build(snap: &Snapshot, on_invalid: OnInvalid) -> Result<Plan, ImportError> {
    let (no_sessions, no_runtimes) = (Vec::new(), Vec::new());
    let mapped = snap.tasks.iter().map(|t| {
        let session = pick_session(snap.sessions.get(&t.id).unwrap_or(&no_sessions));
        let runtime = pick_runtime(snap.runtimes.get(&t.id).unwrap_or(&no_runtimes));
        let has_turn = snap.turn_tasks.contains(&t.id);
        (t.id.clone(), map_task(&Facts { task: t, session, runtime, has_turn }))
    });
    let mut seen = HashSet::new(); // no-mut: tracks the tmux names taken so far
    let (mut tasks, mut skipped) = (Vec::new(), Vec::new()); // no-mut: the two result lists
    for (id, result) in mapped {
        let checked = result.and_then(|r| {
            if seen.insert(r.tmux_session.as_str().to_owned()) {
                Ok(r)
            } else {
                Err(Skip::DuplicateSession(r.tmux_session.as_str().to_owned()))
            }
        });
        match checked {
            Ok(r) => tasks.push(r),
            Err(skip) if on_invalid == OnInvalid::Skip => skipped.push((id, skip)),
            Err(skip) => return Err(ImportError::Invalid { id, skip }),
        }
    }
    Ok(Plan { tasks, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::{GoRuntime, GoSession, GoTask};

    fn snap(ids: &[(&str, &str)]) -> Snapshot {
        let mut s = Snapshot::default(); // no-mut: filled below
        for (i, (id, tmux)) in ids.iter().enumerate() {
            s.tasks.push(GoTask {
                id: (*id).into(),
                title: "t".into(),
                slug: "t".into(),
                origin: "desktop".into(),
                lifecycle: "OPEN".into(),
                turn: "NEW".into(),
                runtime: "PAUSED".into(),
                recovery: "RESUMABLE".into(),
                root_cwd: "/w".into(),
                created_at: format!("2026-12-03T10:00:0{i}Z"),
                updated_at: "2026-12-03T10:00:09Z".into(),
                ..GoTask::default()
            });
            let sid = format!("11111111-2222-4333-8444-55555555555{i}");
            s.sessions.insert((*id).into(), vec![GoSession { id: sid, active: true, ..GoSession::default() }]);
            s.runtimes.insert(
                (*id).into(),
                vec![GoRuntime { id: "r".into(), tmux_session: (*tmux).into(), ..GoRuntime::default() }],
            );
        }
        s
    }

    const A: &str = "0a1b2c3d-0000-4000-8000-000000000001";
    const B: &str = "0a1b2c3d-0000-4000-8000-000000000002";

    #[test]
    fn a_duplicate_tmux_name_skips_the_later_task() {
        let p = build(&snap(&[(A, "lb-0a1b2c-x"), (B, "lb-0a1b2c-x")]), OnInvalid::Skip).unwrap();
        assert_eq!(p.tasks.len(), 1);
        assert_eq!(p.skipped, vec![(B.to_owned(), Skip::DuplicateSession("lb-0a1b2c-x".into()))]);
    }

    #[test]
    fn an_invalid_task_aborts_unless_skip_is_given() {
        let s = snap(&[(A, "lb-0a1b2c-x"), (B, "bad name")]);
        assert!(matches!(build(&s, OnInvalid::Abort), Err(ImportError::Invalid { .. })));
        let p = build(&s, OnInvalid::Skip).unwrap();
        assert_eq!((p.tasks.len(), p.skipped.len()), (1, 1));
    }

    #[test]
    fn only_a_working_turn_with_a_live_or_starting_runtime_is_refused() {
        for (turn, runtime, refused) in [
            ("WORKING", "LIVE", true),
            ("WORKING", "STARTING", true),
            ("WORKING", "INTERRUPTED", false),
            ("WORKING", "PAUSED", false),
            ("WAITING", "LIVE", false),
        ] {
            let mut s = snap(&[(A, "lb-0a1b2c-x")]); // no-mut: one field is set
            s.tasks[0].turn = turn.into();
            s.tasks[0].runtime = runtime.into();
            assert_eq!(check_working(&s).is_err(), refused, "{turn} {runtime}");
        }
    }
}
