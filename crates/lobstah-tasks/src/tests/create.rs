use super::*;

#[test]
fn create_starts_a_session_with_the_launch_argv_and_saves_the_task() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let made = make(&mem, &tmux).create_task(&input("/w/My Proj/")).unwrap();
    assert_eq!(made.task_id.as_str(), "00000100-0000-4000-8000-000000000000");
    assert_eq!(made.runtime_id.as_str(), "00000200-0000-4000-8000-000000000000");
    assert_eq!(made.tmux_session.as_str(), "lb-000001-my-proj");
    let spec = tmux.created.lock().unwrap()[0].clone();
    assert_eq!(spec.name, made.tmux_session);
    assert_eq!(spec.cwd, "/w/My Proj/");
    assert_eq!(
        spec.command,
        [
            "/bin/lobstah",
            "runtime",
            "--task-id",
            "00000100-0000-4000-8000-000000000000",
            "--runtime-id",
            "00000200-0000-4000-8000-000000000000",
            "--",
            "/bin/claude",
            "--session-id",
            "00000300-0000-4000-8000-000000000000",
            "--settings",
            "/cfg/claude-settings.json",
            "--x"
        ]
    );
    assert!(spec.env.contains(&("LOBSTAH_TASK_ID".to_owned(), made.task_id.to_string())));
    assert!(spec.env.contains(&("LOBSTAH_RUNTIME_ID".to_owned(), made.runtime_id.to_string())));
    assert!(spec.env.contains(&("LOBSTAH_SOCKET".to_owned(), "/run/l.sock".to_owned())));
    let row = mem.rows.lock().unwrap()[0].clone();
    assert_eq!(
        (row.title.as_str(), row.lifecycle, row.created_at.as_str()),
        ("My Proj", Lifecycle::Open, "2030-01-02T03:04:05Z")
    );
}

#[test]
fn create_rejects_an_empty_directory_and_starts_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    assert!(matches!(make(&mem, &tmux).create_task(&input("  ")), Err(AppError::InvalidInput(_))));
    assert!(tmux.created.lock().unwrap().is_empty());
}

#[test]
fn a_path_is_validated_as_given_without_trimming() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    assert!(matches!(app.create_task(&input("  ")), Err(AppError::InvalidInput(_))));
    assert!(matches!(app.create_task(&input(" /w/p")), Err(AppError::InvalidInput(_))));
    app.create_task(&input("/w/ p ")).unwrap();
    assert_eq!(tmux.created.lock().unwrap()[0].cwd, "/w/ p ");
    assert_eq!(mem.rows.lock().unwrap()[0].cwd, "/w/ p ");
}

#[test]
fn a_hash_in_the_directory_or_a_launch_argument_is_refused() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    let err = app.create_task(&input("/w/a#b")).unwrap_err();
    assert_eq!(err, AppError::InvalidInput("`#` is not supported in the directory path"));
    let args = NewTask { launch_args: vec!["--name=a#b".to_owned()], ..input("/w/p") };
    assert!(matches!(app.create_task(&args), Err(AppError::InvalidInput(_))));
    let bad_path = LaunchConfig { claude_path: "/b#/claude".to_owned(), ..launch() };
    let other =
        Tasks::new(Box::new(mem.clone()), Box::new(tmux.clone()), Box::new(Fixed), Box::new(Seq::default()), bad_path);
    assert!(matches!(other.create_task(&input("/w/p")), Err(AppError::InvalidInput(_))));
    let bad_settings = LaunchConfig { settings_path: "/c#/s.json".to_owned(), ..launch() };
    let third =
        Tasks::new(Box::new(mem), Box::new(tmux.clone()), Box::new(Fixed), Box::new(Seq::default()), bad_settings);
    assert!(matches!(third.create_task(&input("/w/p")), Err(AppError::InvalidInput(_))));
    assert!(tmux.calls.lock().unwrap().is_empty());
}

#[test]
fn a_long_directory_name_is_collapsed_and_capped_like_a_rename() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    app.create_task(&input(&format!("/w/{}", "ab  cd".repeat(30)))).unwrap();
    let title = mem.rows.lock().unwrap()[0].title.clone();
    assert_eq!(title.chars().count(), naming::TITLE_MAX);
    assert!(!title.contains("  "));
    let renamed = app.rename_task("000001", &format!(" a   b {}", "z".repeat(100))).unwrap();
    assert_eq!(renamed.title.chars().count(), naming::TITLE_MAX);
    assert!(renamed.title.starts_with("a b z"));
}

#[test]
fn two_threads_creating_from_one_directory_get_different_slugs_and_sessions() {
    let (mem, tmux) =
        (Mem::default(), FakeTmux { delay: std::time::Duration::from_millis(100), ..FakeTmux::default() });
    let app = make(&mem, &tmux);
    let made: Vec<Created> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..2).map(|_| s.spawn(|| app.create_task(&input("/w/p")))).collect();
        handles.into_iter().filter_map(|h| h.join().ok()?.ok()).collect()
    });
    assert_eq!(made.len(), 2);
    let rows = mem.rows.lock().unwrap().clone();
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].slug, rows[1].slug);
    assert_ne!(made[0].tmux_session, made[1].tmux_session);
}

#[test]
fn a_failed_session_saves_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux { fail: true, ..FakeTmux::default() });
    assert_eq!(make(&mem, &tmux).create_task(&input("/w/p")), Err(AppError::Runtime));
    assert!(mem.rows.lock().unwrap().is_empty());
}

#[test]
fn a_failed_new_session_runs_one_kill_of_that_exact_name_after_it() {
    let (mem, tmux) = (Mem::default(), FakeTmux { fail: true, ..FakeTmux::default() });
    let _ = make(&mem, &tmux).create_task(&input("/w/p"));
    assert_eq!(*tmux.calls.lock().unwrap(), ["has:lb-000001-p", "create:lb-000001-p", "kill:lb-000001-p"]);
}

#[test]
fn a_name_already_in_tmux_is_refused_and_never_killed() {
    let (mem, tmux) = (Mem::default(), FakeTmux { existing: vec!["lb-000001-p".to_owned()], ..FakeTmux::default() });
    assert_eq!(make(&mem, &tmux).create_task(&input("/w/p")), Err(AppError::Runtime));
    assert_eq!(*tmux.calls.lock().unwrap(), ["has:lb-000001-p"]);
}

#[test]
fn a_bad_directory_is_refused_before_any_tmux_call() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    for cwd in ["rel/dir", "./x", "/w/a\nb", "/w/a\0b"] {
        assert!(matches!(app.create_task(&input(cwd)), Err(AppError::InvalidInput(_))), "{cwd:?}");
    }
    assert!(tmux.calls.lock().unwrap().is_empty());
}

#[test]
fn the_same_directory_twice_gives_different_slugs_and_exact_select_works() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    let first = app.create_task(&input("/w/p")).unwrap();
    let second = app.create_task(&input("/w/p")).unwrap();
    let rows = mem.rows.lock().unwrap().clone();
    assert_eq!((rows[0].slug.as_str(), rows[1].slug.as_str()), ("p", "p-000004"));
    assert_ne!(first.tmux_session, second.tmux_session);
    assert_eq!(second.tmux_session.as_str(), "lb-000004-p-000004");
    assert_eq!(app.get_task("p").unwrap().id, first.task_id);
    assert_eq!(app.get_task("p-000004").unwrap().id, second.task_id);
}

#[test]
fn the_root_directory_gets_the_untitled_title() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    make(&mem, &tmux).create_task(&input("/")).unwrap();
    let row = mem.rows.lock().unwrap()[0].clone();
    assert_eq!((row.title.as_str(), row.slug.as_str()), ("Untitled task 000001", "untitled-task-000001"));
}

#[test]
fn a_failed_save_kills_the_session_it_started() {
    let (mem, tmux) = (Mem { fail_insert: true, ..Mem::default() }, FakeTmux::default());
    assert_eq!(make(&mem, &tmux).create_task(&input("/w/p")), Err(AppError::Storage));
    assert_eq!(*tmux.killed.lock().unwrap(), ["lb-000001-p"]);
}

#[test]
fn rename_works_by_short_id_and_changes_the_title_and_time() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    app.create_task(&input("/w/p")).unwrap();
    let done = app.rename_task(" 000001 ", " New title ").unwrap();
    assert_eq!(done.title, "New title");
    assert_eq!(app.get_task("new title").unwrap().title, "New title");
}

#[test]
fn selector_errors_map_to_not_found_ambiguous_and_invalid() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    app.create_task(&input("/w/shared one")).unwrap();
    app.create_task(&input("/w/other")).unwrap();
    assert_eq!(app.get_task("zzz"), Err(AppError::NotFound));
    assert_eq!(app.get_task("0000"), Err(AppError::Ambiguous));
    assert!(matches!(app.get_task(" "), Err(AppError::InvalidInput(_))));
    assert!(matches!(app.rename_task("other", " "), Err(AppError::InvalidInput(_))));
}

#[test]
fn list_hides_finished_tasks_unless_all() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    app.create_task(&input("/w/a")).unwrap();
    app.create_task(&input("/w/b")).unwrap();
    mem.rows.lock().unwrap()[1].lifecycle = Lifecycle::Done;
    assert_eq!(app.list_tasks(false).unwrap().len(), 1);
    assert_eq!(app.list_tasks(true).unwrap().len(), 2);
}

#[test]
fn a_flag_that_lobstah_owns_is_refused_and_starts_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    for flag in [
        "--resume=abc",
        "-c",
        "--session-id",
        "--settings=x.json",
        "-p",
        "--print",
        "--fork-session",
        "-r",
        "--bare",
        "--safe-mode",
        "--no-session-persistence",
        "--from-pr",
        "--teleport",
        "--bg",
        "--background",
        "--cloud",
        "--environment=e",
        "--desktop",
        "--output-format",
        "--input-format",
        "-w",
        "--worktree=x",
        "--tmux=classic",
        "-wname",
        "-pc",
        "-rabc",
    ] {
        let args = NewTask { launch_args: vec!["--model".to_owned(), flag.to_owned()], ..input("/w/p") };
        assert!(matches!(app.create_task(&args), Err(AppError::InvalidInput(_))), "{flag}");
    }
    assert!(tmux.calls.lock().unwrap().is_empty());
    assert!(mem.rows.lock().unwrap().is_empty());
}

const ADOPTED: &str = "cad99558-ba6a-4ac7-bb00-ab7221f2bd56";

#[test]
fn an_adopted_session_is_stored_and_the_first_start_resumes_it() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    let adopt = NewTask { adopt_session_id: Some(ADOPTED.to_owned()), ..input("/w/p") };
    app.create_task(&adopt).unwrap();
    assert_eq!(mem.rows.lock().unwrap()[0].claude_session_id.as_str(), ADOPTED);
    let command = tmux.created.lock().unwrap()[0].command.clone();
    let at = command.iter().position(|a| a == "--resume").unwrap();
    assert_eq!(command[at + 1], ADOPTED);
    assert!(!command.iter().any(|a| a == "--session-id"), "{command:?}");
}

#[test]
fn a_bad_or_owned_adopted_session_is_refused_and_creates_nothing() {
    let (mem, tmux) = (Mem::default(), FakeTmux::default());
    let app = make(&mem, &tmux);
    let bad = NewTask { adopt_session_id: Some("not-a-uuid".to_owned()), ..input("/w/p") };
    assert!(matches!(app.create_task(&bad), Err(AppError::InvalidInput(_))));
    let adopt = NewTask { adopt_session_id: Some(ADOPTED.to_owned()), ..input("/w/p") };
    app.create_task(&adopt).unwrap();
    let again = NewTask { adopt_session_id: Some(ADOPTED.to_owned()), ..input("/w/q") };
    assert!(matches!(app.create_task(&again), Err(AppError::InvalidInput(_))));
    assert_eq!(mem.rows.lock().unwrap().len(), 1);
}

fn adopted_row_after_a_failed_first_start(mem: &Mem, runtime: Runtime, recovery: Recovery) {
    let app = make(mem, &FakeTmux::default());
    let adopt = NewTask { adopt_session_id: Some(ADOPTED.to_owned()), ..input("/w/p") };
    app.create_task(&adopt).unwrap();
    assert!(mem.rows.lock().unwrap()[0].claude_started);
    let mut rows = mem.rows.lock().unwrap(); // no-mut: edited in place
    (rows[0].runtime, rows[0].recovery) = (runtime, recovery);
}

fn resumes_the_adopted_id(command: &[String]) {
    assert!(command.windows(2).any(|w| w[0] == "--resume" && w[1] == ADOPTED), "{command:?}");
    assert!(!command.iter().any(|a| a == "--session-id"), "{command:?}");
}

#[test]
fn attach_after_a_failed_first_start_of_an_adopted_task_resumes_it() {
    let mem = Mem::default();
    adopted_row_after_a_failed_first_start(&mem, Runtime::Paused, Recovery::None);
    let (app, tmux) = super::attach::with_sessions(&mem, &[]);
    app.attach_task("000001", false).unwrap();
    resumes_the_adopted_id(&tmux.created.lock().unwrap()[0].command);
}

#[test]
fn recover_after_a_failed_first_start_of_an_adopted_task_resumes_it() {
    let mem = Mem::default();
    adopted_row_after_a_failed_first_start(&mem, Runtime::Interrupted, Recovery::InterruptedWork);
    let (app, tmux) = super::attach::with_sessions(&mem, &[]);
    app.recover_task("000001", RecoverAction::Recover).unwrap();
    resumes_the_adopted_id(&tmux.created.lock().unwrap()[0].command);
}
