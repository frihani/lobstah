use super::dispatch::print_tasks;
use super::support::attach_args;
use super::*;
use crate::output::sink::Sink;
use lobstah_core::ids::SessionName;
use serde_json::json;
use std::io;

fn run_with(args: &[&str]) -> (ExitCode, String, String) {
    let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let (out, err) = (Sink::default(), Sink::default());
    let code = run(&owned, &HookEnv::default(), &mut io::empty(), &mut &out, &mut &err);
    (code, out.text(), err.text())
}

fn run_hook(stdin: &str, socket: &std::path::Path) -> (ExitCode, String, String) {
    let hook_env = HookEnv { socket: Some(socket.to_path_buf()), ..HookEnv::default() };
    let (out, err) = (Sink::default(), Sink::default());
    let args = ["hook".to_owned()];
    let code = run(&args, &hook_env, &mut stdin.as_bytes(), &mut &out, &mut &err);
    (code, out.text(), err.text())
}

#[test]
fn hook_exits_0_and_prints_nothing_on_bad_input_or_a_missing_daemon() {
    let dir = crate::testdir::TestDir::new();
    let socket = dir.0.join("none.sock");
    for stdin in ["", "garbage", r#"{"hook_event_name":"Stop"}"#] {
        let (code, out, err) = run_hook(stdin, &socket);
        assert_eq!((code, out.as_str(), err.as_str()), (ExitCode::SUCCESS, "", ""), "{stdin}");
    }
}

#[test]
fn done_and_archive_take_force_and_hook_is_listed() {
    let (_, help, _) = run_with(&["help", "done"]);
    assert!(help.contains("--force"), "{help}");
    let (_, help, _) = run_with(&["help", "archive"]);
    assert!(help.contains("--force"), "{help}");
    assert!(run_with(&[]).1.contains("hook"));
}

#[test]
fn version_flag_and_command_print_the_version() {
    let first = format!("lobstah {}", env!("CARGO_PKG_VERSION"));
    for args in [&["--version"][..], &["-V"], &["-v"], &["version"]] {
        let (code, out, err) = run_with(args);
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 4, "{args:?}: {out}");
        assert_eq!(lines.first().copied(), Some(first.as_str()), "{args:?}");
        assert!(lines.get(1).is_some_and(|l| l.starts_with("  commit: ") && l.len() > "  commit: ".len()), "{out}");
        let date = lines.get(2).and_then(|l| l.strip_prefix("  built:  ")).unwrap_or("");
        let b = date.as_bytes();
        assert!(
            b.len() == 10
                && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() }),
            "{out}"
        );
        assert!(lines.get(3).is_some_and(|l| l.starts_with("  rust:") && l.contains('/')), "{out}");
        assert!(err.is_empty());
    }
}

#[test]
fn a_bare_run_on_a_terminal_prints_help_and_starts_no_task() {
    let (out, err) = (Sink::default(), Sink::default());
    let term = Terminal { stdin: true, stdout: true };
    let code = run_in(&[], &HookEnv::default(), term, &mut io::empty(), &mut &out, &mut &err);
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(out.text().contains("Usage:"), "{}", out.text());
    assert!(err.text().is_empty());
}

#[test]
fn a_short_v_prints_the_version() {
    let (code, out, _) = run_with(&["-v"]);
    assert_eq!(code, ExitCode::SUCCESS);
    assert_eq!(out.lines().count(), 4, "{out}");
    assert_eq!(out.lines().next(), Some(format!("lobstah {}", env!("CARGO_PKG_VERSION"))).as_deref());
}

#[test]
fn no_arguments_print_help_and_exit_0() {
    let (code, out, err) = run_with(&[]);
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(out.contains("Usage:") && out.contains("rename"), "{out}");
    assert!(err.is_empty());
}

#[test]
fn help_for_a_known_command_exits_0() {
    let (code, out, _) = run_with(&["help", "list"]);
    assert_eq!(code, ExitCode::SUCCESS);
    assert!(out.contains("--json"), "{out}");
}

#[test]
fn unknown_command_exits_2() {
    let (code, out, err) = run_with(&["frobnicate"]);
    assert_eq!(code, ExitCode::from(2));
    assert!(out.is_empty());
    assert!(err.starts_with("lobstah: "), "{err}");
}

#[test]
fn help_for_an_unknown_command_exits_2() {
    assert_eq!(run_with(&["help", "frobnicate"]).0, ExitCode::from(2));
}

#[test]
fn a_missing_argument_exits_1_with_a_prefixed_message() {
    let (code, out, err) = run_with(&["rename"]);
    assert_eq!(code, ExitCode::FAILURE);
    assert!(out.is_empty());
    assert!(err.starts_with("lobstah: "), "{err}");
    assert_eq!(run_with(&["rename", "abc"]).0, ExitCode::FAILURE);
}

#[test]
fn an_unknown_flag_on_a_known_command_exits_2() {
    assert_eq!(run_with(&["list", "--bogus"]).0, ExitCode::from(2));
}

#[test]
fn lifecycle_lines_match_the_original_output() {
    let r = json!({"title": "T", "short_id": "ab12cd"});
    assert_eq!(finish_lines(Verb::Done, &r), ["Done: T", "  History is kept. `lobstah reopen` continues it."]);
    assert_eq!(finish_lines(Verb::Archive, &r)[0], "Archived: T");
    assert_eq!(finish_lines(Verb::Reopen, &r), ["Reopened: T"]);
    assert_eq!(finish_lines(Verb::Done, &json!({"title": "T", "already_done": true})), ["T is already done."]);
    assert_eq!(
        finish_lines(Verb::Archive, &json!({"title": "T", "already_archived": true})),
        ["T is already archived."]
    );
    assert_eq!(finish_lines(Verb::Reopen, &json!({"title": "T", "already_open": true})), ["T is already open."]);
    assert_eq!(finish_lines(Verb::Done, &json!({"title": "T", "already_done": false}))[0], "Done: T");
}

#[test]
fn lifecycle_commands_need_a_task() {
    for cmd in ["done", "reopen", "archive"] {
        let (code, out, err) = run_with(&[cmd]);
        assert_eq!((code, out.is_empty()), (ExitCode::FAILURE, true), "{cmd}");
        assert!(err.starts_with("lobstah: "), "{err}");
    }
}

#[test]
fn a_session_name_with_tmux_target_syntax_is_refused_before_exec() {
    for bad in ["lb:1", "lb.1", "lb 1", "", "a#b", "=x"] {
        assert!(SessionName::parse(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn attach_needs_a_terminal_and_builds_an_exact_tmux_vector() {
    assert_eq!(attach_check(false).unwrap_err().to_string(), "attach needs a terminal");
    assert!(attach_check(true).is_ok());
    let name = SessionName::parse("lb-000001-p").unwrap();
    assert_eq!(attach_args("sock", &name).unwrap(), ["-L", "sock", "attach-session", "-t", "=lb-000001-p"]);
    assert_eq!(attach_args("so#ck", &name), None);
    assert_eq!(attach_args("", &name), None);
    assert!(!run_with(&["help", "attach"]).1.contains("--reopen"));
    assert_eq!(run_with(&["attach", "--reopen"]).0, run_with(&["attach"]).0, "the old flag is still accepted");
}

#[test]
fn task_list_prints_the_empty_message_and_json() {
    let sink = Sink::default();
    print_tasks(&mut &sink, &json!([]), false).unwrap();
    assert_eq!(sink.text(), "No tasks. Run `lobstah` in a project directory to start one.\n");
    let sink = Sink::default();
    print_tasks(&mut &sink, &json!([]), true).unwrap();
    assert_eq!(sink.text(), "[]\n");
    let sink = Sink::default();
    print_tasks(&mut &sink, &json!([{"short_id": "ab12cd", "lifecycle": "OPEN", "title": "t"}]), false).unwrap();
    assert_eq!(sink.text(), "ab12cd  OPEN  t\n");
}

struct NoRead;

impl io::Read for NoRead {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("stdin was read")
    }
}

#[test]
fn six_commands_with_no_task_and_no_terminal_fail_and_read_nothing() {
    for (cmd, code, text) in [
        ("done", ExitCode::FAILURE, "name a task, or run this in a terminal to pick one"),
        ("archive", ExitCode::FAILURE, "name a task, or run this in a terminal to pick one"),
        ("reopen", ExitCode::FAILURE, "name a task, or run this in a terminal to pick one"),
        ("stop", ExitCode::from(2), "LOBSTAH_TASK_ID is not set"),
        ("esc", ExitCode::from(2), "LOBSTAH_TASK_ID is not set"),
        ("attach", ExitCode::from(2), "name a task to attach to, or run attach in a terminal to pick one"),
    ] {
        let (out, err) = (Sink::default(), Sink::default());
        let got = run(&[cmd.to_owned()], &HookEnv::default(), &mut NoRead, &mut &out, &mut &err);
        assert_eq!((got, out.text()), (code, String::new()), "{cmd}");
        assert!(err.text().starts_with("lobstah: ") && err.text().contains(text), "{cmd}: {}", err.text());
    }
}

fn non_test_code(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let end = text.find("#[cfg(test)]").unwrap_or(text.len());
    text[..end].lines().enumerate().map(|(i, l)| (i + 1, l)).filter(|(_, l)| !l.trim_start().starts_with("//"))
}

fn rs_files(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rs_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn only_main_locks_stdin_and_stdout() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    // no-mut: the walk fills the list
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    for path in files {
        let name = path.file_name().unwrap();
        let in_tests = path.components().any(|c| c.as_os_str() == "tests") || name == "tests.rs";
        if path == src.join("main.rs") || in_tests {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for (line, code) in non_test_code(&text) {
            let hit = code.contains("stdin().lock()") || code.contains("stdout().lock()");
            assert!(!hit, "{}:{line} locks stdin or stdout again; main holds both locks", path.display());
        }
    }
}
