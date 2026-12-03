use super::*;

const TID: &str = "0a1b2c3d-0000-4000-8000-000000000001";
const SID: &str = "11111111-2222-4333-8444-555555555555";

fn task() -> GoTask {
    GoTask {
        id: TID.into(),
        title: "Fix it".into(),
        slug: "fix-it".into(),
        origin: "desktop".into(),
        lifecycle: "OPEN".into(),
        turn: "WAITING".into(),
        runtime: "PAUSED".into(),
        recovery: "RESUMABLE".into(),
        root_cwd: "/w/x".into(),
        created_at: "2026-12-03T10:20:30.123456789Z".into(),
        updated_at: "2026-12-03T10:25:00.5Z".into(),
        launch_args_json: "[]".into(),
        ..GoTask::default()
    }
}

fn session() -> GoSession {
    GoSession { id: SID.into(), sequence: 1, active: true, ..GoSession::default() }
}

fn runtime() -> GoRuntime {
    GoRuntime {
        id: "r1".into(),
        tmux_session: "lb-0a1b2c-fix-it".into(),
        state: "PAUSED".into(),
        started_at: "2026-12-03T10:20:31Z".into(),
    }
}

fn map_with(t: &GoTask, s: Option<&GoSession>, r: Option<&GoRuntime>, has_turn: bool) -> Result<TaskRecord, Skip> {
    map_task(&Facts { task: t, session: s, runtime: r, has_turn })
}

fn map(t: &GoTask) -> Result<TaskRecord, Skip> {
    map_with(t, Some(&session()), Some(&runtime()), false)
}

fn with(f: impl FnOnce(&mut GoTask)) -> GoTask {
    let mut t = task(); // no-mut: the closure edits one field
    f(&mut t);
    t
}

#[test]
fn a_plain_task_maps_every_column() {
    let r = map(&task()).unwrap();
    assert_eq!(r.id.as_str(), TID);
    assert_eq!(r.short_id.as_str(), "0a1b2c");
    assert_eq!(
        (r.title.as_str(), r.slug.as_str(), r.origin.as_str(), r.cwd.as_str()),
        ("Fix it", "fix-it", "desktop", "/w/x")
    );
    assert_eq!(r.created_at, "2026-12-03T10:20:30Z");
    assert_eq!(r.updated_at, "2026-12-03T10:25:00Z");
    assert_eq!(r.tmux_session.as_str(), "lb-0a1b2c-fix-it");
    assert_eq!(r.claude_session_id.as_str(), SID);
    assert_eq!((r.runtime, r.recovery, r.runtime_id), (Runtime::Paused, Recovery::Resumable, None));
}

#[test]
fn lifecycle_values_map_one_to_one() {
    for (go, want) in [("OPEN", Lifecycle::Open), ("DONE", Lifecycle::Done), ("ARCHIVED", Lifecycle::Archived)] {
        assert_eq!(map(&with(|t| t.lifecycle = go.into())).unwrap().lifecycle, want);
    }
    assert!(matches!(map(&with(|t| t.lifecycle = "GONE".into())), Err(Skip::UnknownValue { field: "lifecycle", .. })));
}

#[test]
fn turn_values_map_one_to_one() {
    for (go, want) in [
        ("NEW", Turn::New),
        ("WORKING", Turn::Working),
        ("WAITING", Turn::Waiting),
        ("QUESTION", Turn::Question),
        ("PERMISSION", Turn::Permission),
        ("ERROR", Turn::Error),
    ] {
        assert_eq!(map(&with(|t| t.turn = go.into())).unwrap().turn, want);
    }
    assert!(matches!(map(&with(|t| t.turn = "".into())), Err(Skip::UnknownValue { field: "turn", .. })));
}

#[test]
fn settled_runtime_values_are_kept() {
    for (go, want) in [("PAUSED", Runtime::Paused), ("INTERRUPTED", Runtime::Interrupted), ("NONE", Runtime::None)] {
        assert_eq!(map(&with(|t| t.runtime = go.into())).unwrap().runtime, want);
    }
    assert!(matches!(map(&with(|t| t.runtime = "UP".into())), Err(Skip::UnknownValue { field: "runtime", .. })));
}

#[test]
fn live_and_starting_tasks_are_never_imported_as_live() {
    for go in ["LIVE", "STARTING"] {
        let calm = map(&with(|t| t.runtime = go.into())).unwrap();
        assert_eq!((calm.runtime, calm.recovery), (Runtime::Paused, Recovery::Resumable), "{go}");
        for turn in ["WORKING", "QUESTION", "PERMISSION"] {
            let cut = map(&with(|t| {
                t.runtime = go.into();
                t.turn = turn.into();
            }))
            .unwrap();
            assert_eq!((cut.runtime, cut.recovery), (Runtime::Interrupted, Recovery::InterruptedWork), "{go} {turn}");
        }
        let done = map(&with(|t| {
            t.runtime = go.into();
            t.lifecycle = "DONE".into();
        }))
        .unwrap();
        assert_eq!((done.runtime, done.recovery), (Runtime::None, Recovery::None));
    }
}

#[test]
fn recovery_values_map_and_the_two_extra_ones_become_interrupted_work() {
    for (go, want) in [
        ("NONE", Recovery::None),
        ("RESUMABLE", Recovery::Resumable),
        ("INTERRUPTED_WORK", Recovery::InterruptedWork),
        ("RECOVERING", Recovery::Recovering),
    ] {
        assert_eq!(map(&with(|t| t.recovery = go.into())).unwrap().recovery, want);
    }
    for go in ["SALVAGEABLE", "RECOVERY_FAILED"] {
        let r = map(&with(|t| t.recovery = go.into())).unwrap();
        assert_eq!((r.runtime, r.recovery), (Runtime::Interrupted, Recovery::InterruptedWork), "{go}");
    }
    assert!(matches!(map(&with(|t| t.recovery = "X".into())), Err(Skip::UnknownValue { field: "recovery", .. })));
}

#[test]
fn a_closed_task_with_a_salvageable_recovery_imports_with_nothing_to_recover() {
    for lifecycle in ["DONE", "ARCHIVED"] {
        for go in ["SALVAGEABLE", "RECOVERY_FAILED"] {
            let r = map(&with(|t| {
                t.lifecycle = lifecycle.into();
                t.recovery = go.into();
            }))
            .unwrap();
            assert_eq!((r.runtime, r.recovery), (Runtime::None, Recovery::None), "{lifecycle} {go}");
        }
    }
}

#[test]
fn an_interrupted_task_with_a_working_turn_stays_interrupted_work() {
    let r = map(&with(|t| {
        t.runtime = "INTERRUPTED".into();
        t.recovery = "INTERRUPTED_WORK".into();
        t.turn = "WORKING".into();
    }))
    .unwrap();
    assert_eq!((r.runtime, r.recovery, r.turn), (Runtime::Interrupted, Recovery::InterruptedWork, Turn::Working));
}

#[test]
fn ids_empty_fields_and_titles() {
    assert_eq!(map(&with(|t| t.id = "nope".into())), Err(Skip::BadId));
    assert_eq!(map(&with(|t| t.id = TID.to_uppercase())).unwrap().id.as_str(), TID);
    assert_eq!(map(&with(|t| t.origin.clear())), Err(Skip::EmptyField("origin")));
    assert_eq!(map(&with(|t| t.root_cwd.clear())), Err(Skip::EmptyField("root_cwd")));
    let r = map(&with(|t| {
        t.title.clear();
        t.slug.clear();
    }))
    .unwrap();
    assert_eq!((r.title.as_str(), r.slug.as_str()), ("Untitled task 0a1b2c", "untitled-task-0a1b2c"));
}

#[test]
fn session_and_runtime_rows_are_required_and_checked() {
    let t = task();
    assert_eq!(map_with(&t, None, Some(&runtime()), false), Err(Skip::NoSession));
    assert_eq!(map_with(&t, Some(&session()), None, false), Err(Skip::NoRuntime));
    let upper = GoSession { id: "AAAAAAAA-2222-4333-8444-555555555555".into(), ..session() };
    assert!(matches!(map_with(&t, Some(&upper), Some(&runtime()), false), Err(Skip::BadSessionId(_))));
    for bad in ["has space", "bad_name", "lb-é-x", ""] {
        let r = GoRuntime { tmux_session: bad.into(), ..runtime() };
        assert!(matches!(map_with(&t, Some(&session()), Some(&r), false), Err(Skip::BadSessionName(_))), "{bad}");
    }
}

#[test]
fn times_normalize_and_fall_back() {
    assert!(matches!(map(&with(|t| t.created_at = "soon".into())), Err(Skip::BadTime(_))));
    assert_eq!(map(&with(|t| t.updated_at = "soon".into())).unwrap().updated_at, "2026-12-03T10:20:30Z");
    let done = with(|t| t.lifecycle = "DONE".into());
    assert_eq!(map(&done).unwrap().completed_at.as_deref(), Some("2026-12-03T10:25:00Z"));
    let stamped = with(|t| {
        t.lifecycle = "ARCHIVED".into();
        t.completed_at = Some("2026-12-04T01:02:03.4Z".into());
    });
    assert_eq!(map(&stamped).unwrap().completed_at.as_deref(), Some("2026-12-04T01:02:03Z"));
    assert_eq!(map(&task()).unwrap().completed_at, None);
}

#[test]
fn launch_args_survive_odd_strings_and_bad_json_is_refused() {
    let odd = with(|t| t.launch_args_json = r#"["--a","","with space","x\u001fy"]"#.into());
    assert_eq!(map(&odd).unwrap().launch_args, vec!["--a", "", "with space", "x\u{1f}y"]);
    for bad in ["not json", "[1]", r#"{"a":1}"#] {
        assert_eq!(map(&with(|t| t.launch_args_json = bad.into())), Err(Skip::BadLaunchArgs), "{bad}");
    }
    assert!(map(&with(|t| t.launch_args_json.clear())).unwrap().launch_args.is_empty());
}

#[test]
fn claude_started_follows_the_evidence() {
    let t = task();
    assert!(!map_with(&t, Some(&session()), Some(&runtime()), false).unwrap().claude_started);
    assert!(map_with(&t, Some(&session()), Some(&runtime()), true).unwrap().claude_started);
    let adopted = GoSession { adopted: true, ..session() };
    assert!(map_with(&t, Some(&adopted), Some(&runtime()), false).unwrap().claude_started);
    let transcript = GoSession { transcript_path: Some("/t.jsonl".into()), ..session() };
    assert!(map_with(&t, Some(&transcript), Some(&runtime()), false).unwrap().claude_started);
    assert!(map(&with(|t| t.runtime = "LIVE".into())).unwrap().claude_started);
}

#[test]
fn the_current_session_and_runtime_are_picked() {
    let s = [
        GoSession { id: "a".into(), sequence: 3, active: false, ..GoSession::default() },
        GoSession { id: "b".into(), sequence: 1, active: true, ..GoSession::default() },
    ];
    assert_eq!(pick_session(&s).unwrap().id, "b");
    let r = [
        GoRuntime { id: "x".into(), started_at: "2026-01-01T00:00:00Z".into(), ..GoRuntime::default() },
        GoRuntime { id: "y".into(), started_at: "2026-01-01T00:00:00Z".into(), ..GoRuntime::default() },
        GoRuntime { id: "z".into(), started_at: "2025-01-01T00:00:00Z".into(), ..GoRuntime::default() },
    ];
    assert_eq!(pick_runtime(&r).unwrap().id, "y");
    assert!(pick_session(&[]).is_none() && pick_runtime(&[]).is_none());
}
