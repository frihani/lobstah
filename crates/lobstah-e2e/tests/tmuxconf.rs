//! Stage 9: the generated tmux options, and `done --current` or `archive --current` inside a managed terminal.
//! The harness reads tmux options only through its read-only helper on the sandbox socket.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`.
//! No case runs against the original. Its tmux file and `--current` differ from the rewrite.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, Output, Sandbox};
use serde_json::json;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);

// no-mut: the polled closure may keep state
fn poll<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(start.elapsed() < LIMIT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn setup() -> Option<(Sandbox, PathBuf)> {
    let bin = common::bin()?;
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return None;
    }
    let sb = common::sandbox(&bin);
    let log = sb.install_fake_claude().unwrap();
    Some((sb, log))
}

fn conf_path(sb: &Sandbox) -> PathBuf {
    sb.root().join("c").join("tmux.conf")
}

fn conf(sb: &Sandbox) -> String {
    std::fs::read_to_string(conf_path(sb)).unwrap()
}

struct Task {
    id: String,
    runtime_id: String,
    tmux: String,
}

fn create(sb: &Sandbox) -> Task {
    let cwd = sb.root().join("w").join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let s = |k: &str| r[k].as_str().ok_or(format!("missing {k}: {r}")).unwrap().to_owned();
    Task { id: s("task_id"), runtime_id: s("runtime_id"), tmux: s("tmux_session") }
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    let t = r["tasks"].as_array().unwrap().iter().find(|t| t["id"] == id).cloned().unwrap();
    t[k].as_str().unwrap_or_default().to_owned()
}

fn has_session(sb: &Sandbox, name: &str) -> bool {
    sb.tmux(&["has-session", "-t", name]).unwrap().status == Some(0)
}

fn global_options(sb: &Sandbox) -> String {
    let o = sb.tmux(&["show-options", "-g"]).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    o.stdout
}

fn server_options(sb: &Sandbox) -> String {
    let o = sb.tmux(&["show-options", "-s"]).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    o.stdout
}

/// What a key runs in the prefix table, or `None` when it is unbound.
fn binding(sb: &Sandbox, key: &str) -> Option<String> {
    let o = sb.tmux(&["list-keys", "-T", "prefix"]).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    o.stdout.lines().find_map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let at = words.iter().position(|w| *w == "prefix")?;
        (words.get(at + 1) == Some(&key)).then(|| words[at + 2..].join(" "))
    })
}

fn wait_session_id(log: &Path) -> String {
    let argv = poll("the fake claude argv", || std::fs::read_to_string(log).ok().filter(|s| s.contains("\n---\n")));
    let words: Vec<&str> = argv.lines().collect();
    let at = words.iter().position(|w| *w == "--session-id").unwrap();
    words[at + 1].to_owned()
}

/// Make the runtime LIVE and the turn WORKING.
fn make_working(sb: &Sandbox, t: &Task, log: &Path) {
    let sid = wait_session_id(log);
    let cwd = sb.root().join("w").join("proj");
    let start = json!({"hook_event_name": "SessionStart", "session_id": sid, "cwd": cwd.to_string_lossy(),
        "transcript_path": "", "source": "startup"});
    assert_eq!(sb.hook(&t.id, &t.runtime_id, &start).unwrap(), Some(0));
    poll("runtime LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    let prompt = json!({"hook_event_name": "UserPromptSubmit", "session_id": sid, "prompt": "hi"});
    assert_eq!(sb.hook(&t.id, &t.runtime_id, &prompt).unwrap(), Some(0));
    poll("turn WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

fn as_task(t: &Task) -> [(&'static str, String); 1] {
    [("LOBSTAH_TASK_ID", t.id.clone())]
}

fn one_line_failure(o: &Output) {
    assert_ne!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert_eq!(o.stdout, "");
    assert_eq!(o.stderr.lines().count(), 1, "{}", o.stderr);
    assert!(o.stderr.starts_with("lobstah: "), "{}", o.stderr);
}

/// The prompt names the verb, the title and the state.
fn assert_asked(sb: &Sandbox, t: &Task, o: &Output, head: &str) {
    let title = field(sb, &t.id, "title");
    assert!(!title.is_empty() && o.stdout.starts_with(head), "{}", o.stdout);
    assert!(o.stdout.contains(&title), "{}", o.stdout);
    assert!(o.stdout.contains("State: OPEN"), "{}", o.stdout);
    assert!(o.stdout.contains("Last activity: "), "{}", o.stdout);
}

fn fake_tool(sb: &Sandbox, name: &str) -> PathBuf {
    let path = sb.path_dir().join(name);
    std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn restart<'a>(sb: &'a Sandbox, old: Daemon<'a>) -> Daemon<'a> {
    old.stop().unwrap();
    drop(old);
    Daemon::start(sb).unwrap()
}

#[test]
fn x01_the_file_is_written_at_daemon_start_with_mode_0600_and_the_options() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let path = conf_path(&sb);
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let text = conf(&sb);
    let first = text.lines().next().unwrap();
    assert!(first.starts_with("# Generated by Lobstah") && first.contains("overwritten"), "{first}");
    for want in ["set-option -g status off", "set-option -g history-limit 50000", "set-option -g mouse on"] {
        assert!(text.lines().any(|l| l == want), "{want}: {text}");
    }
    let leftovers = std::fs::read_dir(sb.root().join("c")).unwrap().filter_map(Result::ok);
    assert!(leftovers.filter(|e| e.file_name().to_string_lossy().contains("tmp")).count() == 0);
}

#[test]
fn x02_the_done_binding_names_the_binary_under_test() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let bin = std::fs::canonicalize(common::bin().unwrap()).unwrap();
    let text = conf(&sb);
    let line = text.lines().find(|l| l.starts_with("bind-key D ")).unwrap();
    assert!(line.contains("display-popup"), "{line}");
    assert!(line.contains(bin.to_str().unwrap()), "{line}");
    assert!(line.contains("done --current"), "{line}");
    assert!(!text.lines().any(|l| l.starts_with("bind-key d ")), "{text}");
}

#[test]
fn x03_a_file_that_differs_is_rewritten_at_the_next_start() {
    let Some((sb, _log)) = setup() else { return };
    let d = common::started(&sb);
    let want = conf(&sb);
    std::fs::write(conf_path(&sb), "set-option -g status on\n").unwrap();
    let _d = restart(&sb, d);
    assert_eq!(conf(&sb), want);
    assert_eq!(std::fs::metadata(conf_path(&sb)).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn x04_a_file_that_matches_is_left_alone() {
    let Some((sb, _log)) = setup() else { return };
    let d = common::started(&sb);
    let before = std::fs::metadata(conf_path(&sb)).unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    let _d = restart(&sb, d);
    let after = std::fs::metadata(conf_path(&sb)).unwrap();
    assert_eq!((before.ino(), before.mtime(), before.mtime_nsec()), (after.ino(), after.mtime(), after.mtime_nsec()));
}

#[test]
fn x05_a_new_server_has_the_options() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    assert!(has_session(&sb, &t.tmux));
    let opts = global_options(&sb);
    for want in ["status off", "history-limit 50000", "mouse on"] {
        assert!(opts.lines().any(|l| l == want), "{want}: {opts}");
    }
}

#[test]
fn x06_the_server_binds_capital_d_to_the_popup_and_keeps_lower_case_d_as_detach() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    create(&sb);
    let bin = std::fs::canonicalize(common::bin().unwrap()).unwrap();
    let big = binding(&sb, "D").unwrap();
    assert!(big.starts_with("display-popup"), "{big}");
    assert!(big.contains(bin.to_str().unwrap()) && big.contains("done --current"), "{big}");
    assert_eq!(binding(&sb, "d").as_deref(), Some("detach-client"));
}

#[test]
fn x07_a_server_that_ran_before_a_restart_gets_the_options_at_the_next_session() {
    let Some((sb, _log)) = setup() else { return };
    let d = common::started(&sb);
    let stale = conf(&sb).replace("history-limit 50000", "history-limit 1234").replace("mouse on", "mouse off");
    std::fs::write(conf_path(&sb), stale).unwrap();
    create(&sb);
    let old = global_options(&sb);
    assert!(old.lines().any(|l| l == "history-limit 1234") && old.lines().any(|l| l == "mouse off"), "{old}");
    let d = restart(&sb, d);
    let second = create(&sb);
    assert!(has_session(&sb, &second.tmux));
    let opts = global_options(&sb);
    for want in ["status off", "history-limit 50000", "mouse on"] {
        assert!(opts.lines().any(|l| l == want), "{want}: {opts}");
    }
    drop(d);
}

#[test]
fn x08_a_clipboard_tool_on_the_path_sets_the_copy_command() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let Some((sb, _log)) = setup() else { return };
    let tool = fake_tool(&sb, "xclip");
    let _d = common::started(&sb);
    let text = conf(&sb);
    let line = text.lines().find(|l| l.contains("copy-command")).unwrap();
    assert!(line.contains(tool.to_str().unwrap()) && line.contains("-selection clipboard -in"), "{line}");
    create(&sb);
    let opts = server_options(&sb);
    let shown = opts.lines().find(|l| l.starts_with("copy-command")).unwrap();
    assert!(shown.contains(tool.to_str().unwrap()), "{shown}");
}

#[test]
fn x09_no_clipboard_tool_leaves_the_option_out() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    assert!(!conf(&sb).contains("copy-command"));
    create(&sb);
    let opts = server_options(&sb);
    let shown = opts.lines().find(|l| l.starts_with("copy-command")).unwrap();
    assert!(shown.ends_with("''") || shown.ends_with("\"\""), "{shown}");
}

#[test]
fn x10_the_users_tmux_file_and_default_server_are_not_used() {
    let Some((sb, _log)) = setup() else { return };
    let marker = sb.root().join("h").join(".tmux.conf");
    let body = "set -g status-left LOBSTAH_MARKER_LEFT\nset -g @lobstah_marker yes\n";
    std::fs::write(&marker, body).unwrap();
    let _d = common::started(&sb);
    create(&sb);
    let opts = global_options(&sb);
    assert!(!opts.contains("LOBSTAH_MARKER_LEFT") && !opts.contains("@lobstah_marker"), "{opts}");
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), body);
    let names: Vec<String> = std::fs::read_dir(sb.root().join("t"))
        .unwrap()
        .filter_map(Result::ok)
        .flat_map(|dir| std::fs::read_dir(dir.path()).into_iter().flatten().filter_map(Result::ok))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.is_empty() && names.iter().all(|n| n.starts_with("acc-")), "{names:?}");
}

#[test]
fn x11_options_that_cannot_be_applied_do_not_fail_the_task_start() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    std::fs::remove_file(conf_path(&sb)).unwrap();
    std::fs::create_dir(conf_path(&sb)).unwrap();
    let t = create(&sb);
    assert!(has_session(&sb, &t.tmux));
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
}

#[test]
fn x12_done_current_marks_the_task_done_and_ends_its_session() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    assert!(has_session(&sb, &t.tmux));
    let o = sb.cli_free_input(&["done", "--current"], &as_task(&t), "\n").unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert_eq!(o.stderr, "");
    assert_asked(&sb, &t, &o, "Complete task");
    assert!(o.stdout.contains("Done: "), "{}", o.stdout);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
    assert!(!has_session(&sb, &t.tmux));
    let again = sb.cli_free_input(&["done", "--current"], &as_task(&t), "\n").unwrap();
    assert_eq!(again.status, Some(0), "{} {}", again.stdout, again.stderr);
    assert!(again.stdout.contains("already done"), "{}", again.stdout);
}

#[test]
fn x13_done_current_without_the_variable_fails_with_one_line() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    let o = sb.cli_free(&["done", "--current"], &[]).unwrap();
    one_line_failure(&o);
    assert!(o.stderr.contains("LOBSTAH_TASK_ID") || o.stderr.contains("managed"), "{}", o.stderr);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    assert!(has_session(&sb, &t.tmux));
}

#[test]
fn x14_current_together_with_a_task_argument_is_refused() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    for verb in ["done", "archive"] {
        for args in [vec![verb, "--current", t.id.as_str()], vec![verb, t.id.as_str(), "--current"]] {
            let o = sb.cli_free(&args, &as_task(&t)).unwrap();
            one_line_failure(&o);
        }
    }
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    assert!(has_session(&sb, &t.tmux));
}

#[test]
fn x15_done_current_on_a_working_turn_asks_first_and_only_enter_confirms() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    make_working(&sb, &t, &log);
    for input in ["", "n\n", "\u{1b}\n"] {
        let o = sb.cli_free_input(&["done", "--current"], &as_task(&t), input).unwrap();
        assert_eq!(o.status, Some(0), "{input:?}: {} {}", o.stdout, o.stderr);
        assert!(o.stdout.contains("still working"), "{}", o.stdout);
        assert!(!o.stdout.contains("Done: "), "{}", o.stdout);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN", "{input:?}");
        assert!(has_session(&sb, &t.tmux));
    }
    let o = sb.cli_free_input(&["done", "--current"], &as_task(&t), "\n").unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert!(o.stdout.contains("Done: "), "{}", o.stdout);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
    assert!(!has_session(&sb, &t.tmux));
}

#[test]
fn x16_done_current_force_skips_the_question_on_a_working_turn() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    make_working(&sb, &t, &log);
    let o = sb.cli_free(&["done", "--current", "--force"], &as_task(&t)).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
    assert!(!has_session(&sb, &t.tmux));
}

#[test]
fn x17_archive_current_archives_the_task_and_without_the_variable_fails() {
    let Some((sb, log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    one_line_failure(&sb.cli_free(&["archive", "--current"], &[]).unwrap());
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    make_working(&sb, &t, &log);
    let o = sb.cli_free_input(&["archive", "--current"], &as_task(&t), "").unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    let o = sb.cli_free_input(&["archive", "--current"], &as_task(&t), "\n").unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert_asked(&sb, &t, &o, "Archive task");
    assert!(o.stdout.contains("Claude is still working") && o.stdout.contains("Archived: "), "{}", o.stdout);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "ARCHIVED");
    assert!(!has_session(&sb, &t.tmux));
}

#[test]
fn x18_an_unknown_task_in_the_variable_fails_with_one_line() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    let gone = [("LOBSTAH_TASK_ID", "00000000-0000-4000-8000-000000000009".to_owned())];
    one_line_failure(&sb.cli_free(&["done", "--current"], &gone).unwrap());
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
}

#[test]
fn x19_help_lists_current_for_done_and_archive() {
    let Some((sb, _log)) = setup() else { return };
    for verb in ["done", "archive"] {
        let o = sb.cli_free(&["help", verb], &[]).unwrap();
        assert_eq!(o.status, Some(0), "{verb}: {}", o.stderr);
        assert!(o.stdout.contains("--current") && o.stdout.contains("--force"), "{verb}: {}", o.stdout);
    }
}

#[test]
fn x20_an_n_cancels_done_and_archive_and_leaves_the_task_open() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    for verb in ["done", "archive"] {
        let o = sb.cli_free_input(&[verb, "--current"], &as_task(&t), "n\n").unwrap();
        assert_eq!(o.status, Some(0), "{verb}: {} {}", o.stdout, o.stderr);
        assert!(o.stdout.contains("Nothing changed."), "{}", o.stdout);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN", "{verb}");
        assert!(has_session(&sb, &t.tmux), "{verb}");
    }
}

#[test]
fn x21_end_of_input_cancels_and_leaves_the_task_open() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    for verb in ["done", "archive"] {
        let o = sb.cli_free_input(&[verb, "--current"], &as_task(&t), "").unwrap();
        assert_eq!(o.status, Some(0), "{verb}: {} {}", o.stdout, o.stderr);
        assert!(o.stdout.contains("Nothing changed."), "{}", o.stdout);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN", "{verb}");
        assert!(has_session(&sb, &t.tmux), "{verb}");
    }
}

#[test]
fn x22_force_skips_the_prompt_for_done_and_archive() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    let o = sb.cli_free(&["archive", "--current", "--force"], &as_task(&t)).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert!(!o.stdout.contains("Archive task") && !o.stdout.contains("[Enter]"), "{}", o.stdout);
    assert_eq!(field(&sb, &t.id, "lifecycle"), "ARCHIVED");
    let u = create(&sb);
    let o = sb.cli_free(&["done", "--current", "--force"], &as_task(&u)).unwrap();
    assert_eq!(o.status, Some(0), "{} {}", o.stdout, o.stderr);
    assert!(!o.stdout.contains("[Enter]") && o.stdout.contains("Done: "), "{}", o.stdout);
    assert_eq!(field(&sb, &u.id, "lifecycle"), "DONE");
}

#[test]
fn x23_a_stale_id_fails_and_changes_nothing() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    let gone = [("LOBSTAH_TASK_ID", "00000000-0000-4000-8000-000000000009".to_owned())];
    for verb in ["done", "archive"] {
        let o = sb.cli_free_input(&[verb, "--current"], &gone, "\n").unwrap();
        one_line_failure(&o);
        assert!(o.stderr.contains("no task has the id"), "{}", o.stderr);
    }
    assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
    assert!(has_session(&sb, &t.tmux));
}

#[test]
fn x24_a_short_id_or_title_fragment_in_the_variable_is_refused() {
    let Some((sb, _log)) = setup() else { return };
    let _d = common::started(&sb);
    let t = create(&sb);
    let title = field(&sb, &t.id, "title");
    let fragment = title.split_whitespace().next().unwrap().to_owned();
    for value in [field(&sb, &t.id, "short_id"), field(&sb, &t.id, "slug"), fragment, t.id[..8].to_owned()] {
        let env = [("LOBSTAH_TASK_ID", value.clone())];
        let o = sb.cli_free_input(&["done", "--current"], &env, "\n").unwrap();
        one_line_failure(&o);
        let o = sb.cli_free(&["archive", "--current", "--force"], &env).unwrap();
        one_line_failure(&o);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN", "{value}");
    }
    assert!(has_session(&sb, &t.tmux));
}
