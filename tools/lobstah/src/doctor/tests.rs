use super::*;
use crate::doctor_checks::Check;
use crate::doctor_facts::{Doc, Node, Run, Sessions, Tool};
use crate::paths::Dirs;
use std::path::PathBuf;

fn facts(ping: Ping, tmux: Option<&str>) -> Facts {
    let exe = PathBuf::from("/opt/lobstah");
    let none = Doc { node: Node::Missing, text: None };
    let tool = |p: Option<&str>| Tool {
        path: p.map(PathBuf::from),
        run: p.map_or(Run::NotRun, |_| Run::Out("tmux 3.4".into())),
    };
    Facts {
        exe: Some(exe),
        dirs: Ok(Dirs { config: "/c".into(), state: "/s".into() }),
        config_env: None,
        state_env: None,
        config_node: Node::Dir { mode: 0o755 },
        state_node: Node::Dir { mode: 0o700 },
        tmux: tool(tmux),
        claude: Tool { path: Some("/bin/claude".into()), run: Run::Out("2.1.0".into()) },
        socket: Ok("/s/lobstah.sock".into()),
        ping,
        db: Node::File { mode: 0o600 },
        tmux_socket: "lobstah".into(),
        sessions: Sessions::Count(0),
        settings: Ok(("/c/s.json".into(), none.clone())),
        tmux_conf: Ok(("/c/tmux.conf".into(), none.clone())),
        service: Ok(("/svc/lobstah.service".into(), none)),
        first_on_path: None,
    }
}

fn names(list: &[Check]) -> Vec<&str> {
    list.iter().map(|c| c.name).collect()
}

#[test]
fn the_checks_come_in_order() {
    let list = evaluate(&facts(Ping::Answer(None), Some("/bin/tmux")), "1.0.0");
    assert_eq!(
        names(&list),
        [
            "binary",
            "config dir",
            "state dir",
            "tmux",
            "claude",
            "daemon",
            "database",
            "tmux server",
            "claude settings",
            "tmux options",
            "service",
            "PATH",
            "telegram"
        ]
    );
}

#[test]
fn a_down_daemon_fails_and_skips_the_database_only() {
    let list = evaluate(&facts(Ping::Down("refused".into()), Some("/bin/tmux")), "1.0.0");
    let status = |n: &str| list.iter().find(|c| c.name == n).map(|c| c.status);
    assert_eq!(status("daemon"), Some(Status::Fail));
    assert_eq!(status("database"), Some(Status::Skip));
    assert_eq!(status("tmux server"), Some(Status::Ok));
    assert_eq!(exit_code(&list), ExitCode::FAILURE);
}

#[test]
fn missing_tmux_skips_the_server_check() {
    let list = evaluate(&facts(Ping::Answer(None), None), "1.0.0");
    let status = |n: &str| list.iter().find(|c| c.name == n).map(|c| c.status);
    assert_eq!((status("tmux"), status("tmux server")), (Some(Status::Fail), Some(Status::Skip)));
}

#[test]
fn a_warning_keeps_exit_0() {
    let list = [Check::warn("a", "d".into(), "f".into()), Check::ok("b", "d".into())];
    assert_eq!(exit_code(&list), ExitCode::SUCCESS);
    assert_eq!(exit_code(&[Check::fail("a", "d".into(), "f".into())]), ExitCode::FAILURE);
}

#[test]
fn text_has_one_line_per_check_and_a_fix_line_for_a_problem() {
    let text = render_text(&[
        Check::ok("one", "fine".into()),
        Check::fail("two", "broken".into(), "fix it".into()),
        Check::skip("three", "why"),
    ]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4);
    assert!(lines[0].starts_with("ok   one"));
    assert!(lines[1].starts_with("fail two"));
    assert_eq!(lines[2].trim(), "fix: fix it");
    assert!(lines[3].starts_with("skip three"));
}

#[test]
fn json_is_an_array_of_four_key_objects() {
    let v = render_json(&[Check::ok("one", "fine".into()), Check::warn("two", "d".into(), "f".into())]);
    let items = v.as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0], json!({"name": "one", "status": "ok", "detail": "fine", "fix": null}));
    assert_eq!(items[1]["fix"], "f");
}

#[test]
fn format_follows_the_flag() {
    assert_eq!((Format::from_flag(true), Format::from_flag(false)), (Format::Json, Format::Text));
}

fn unknown_dirs() -> Facts {
    let mut f = facts(Ping::Down("the state dir is unknown".into()), Some("/bin/tmux")); // no-mut: fields are set below
    f.dirs = Err("HOME is not set".into());
    f.socket = Err("HOME is not set".into());
    f.config_node = Node::Missing;
    f.state_node = Node::Missing;
    f.db = Node::Missing;
    f.settings = Err("the config dir is unknown".into());
    f.tmux_conf = Err("the config dir is unknown".into());
    f
}

#[test]
fn unknown_dirs_give_one_failure_and_skips() {
    let list = evaluate(&unknown_dirs(), "1.0.0");
    let status = |n: &str| list.iter().find(|c| c.name == n).map(|c| c.status);
    assert_eq!((status("config dir"), status("state dir")), (Some(Status::Fail), Some(Status::Fail)));
    for n in ["daemon", "database", "claude settings", "tmux options"] {
        assert_eq!(status(n), Some(Status::Skip), "{n}");
    }
    let daemon = list.iter().find(|c| c.name == "daemon").unwrap();
    assert_eq!(daemon.detail, "the state dir is unknown");
    assert!(list.iter().filter(|c| c.status == Status::Skip).all(|c| c.fix.is_none()));
    assert!(!render_text(&list).contains("shorten"));
}

#[test]
fn a_too_long_socket_path_still_fails_the_daemon_with_the_shorten_fix() {
    let mut f = facts(Ping::Down("too long".into()), Some("/bin/tmux")); // no-mut: the socket is replaced below
    f.socket = Err("socket path is too long".into());
    let list = evaluate(&f, "1.0.0");
    let daemon = list.iter().find(|c| c.name == "daemon").unwrap();
    assert_eq!(daemon.status, Status::Fail);
    assert_eq!(daemon.fix.as_deref(), Some("shorten the state directory path"));
}

mod limited {
    use crate::doctor_facts::{Run, TOOL_LIMIT, run_limited};
    use crate::testdir::TestDir;
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    fn script(dir: &TestDir, body: &str) -> std::path::PathBuf {
        let path = dir.0.join("prog");
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn a_grandchild_holding_stdout_does_not_block() {
        let dir = TestDir::new();
        let prog = script(&dir, "sleep 30 &\necho hi\n");
        let start = Instant::now();
        let run = run_limited(&prog, &[], TOOL_LIMIT);
        assert!(start.elapsed() < TOOL_LIMIT, "{:?}", start.elapsed());
        assert_eq!(run, Run::Out("hi".into()));
    }

    #[test]
    fn large_output_is_kept_short_and_is_not_a_timeout() {
        let dir = TestDir::new();
        let prog = script(&dir, "head -c 300000 /dev/zero | tr '\\0' a\n");
        let run = run_limited(&prog, &[], TOOL_LIMIT);
        assert!(matches!(&run, Run::Out(t) if !t.is_empty() && t.len() <= 4096), "{run:?}");
    }

    #[test]
    fn a_hang_ends_near_the_limit() {
        let dir = TestDir::new();
        let prog = script(&dir, "exec /bin/sleep 60\n");
        let start = Instant::now();
        assert_eq!(run_limited(&prog, &[], TOOL_LIMIT), Run::Timeout);
        assert!(start.elapsed() < TOOL_LIMIT * 3, "{:?}", start.elapsed());
        assert!(start.elapsed() >= TOOL_LIMIT - Duration::from_millis(100));
    }

    #[test]
    fn a_failing_program_reports_stderr() {
        let dir = TestDir::new();
        let prog = script(&dir, "echo oops >&2\nexit 3\n");
        assert_eq!(run_limited(&prog, &[], TOOL_LIMIT), Run::Failed("oops".into()));
    }
}
