use super::*;
use crate::doctor_facts::{Doc, Node, Ping, Run, Sessions, Tool};
use std::path::{Path, PathBuf};

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn tool(run: Run) -> Tool {
    Tool { path: Some(p("/bin/x")), run }
}

fn doc(mode: u32, text: &str) -> Doc {
    Doc { node: Node::File { mode }, text: Some(text.to_owned()) }
}

fn place(d: Doc) -> (std::path::PathBuf, Doc) {
    (p("/c/f"), d)
}

fn hooks_for(exe: &str) -> String {
    settings::generate(exe).to_string()
}

#[test]
fn binary_names_the_path_and_version() {
    let c = binary(Some(Path::new("/opt/lobstah")), "0.1.0");
    assert_eq!((c.status, c.detail.as_str()), (Status::Ok, "/opt/lobstah 0.1.0"));
    assert_eq!(binary(None, "0.1.0").status, Status::Fail);
}

#[test]
fn dir_states() {
    let path = Path::new("/s");
    let state = |node: &Node| dir(DirKind::State, Ok(path), None, node);
    assert_eq!(state(&Node::Dir { mode: 0o700 }).status, Status::Ok);
    let wide = state(&Node::Dir { mode: 0o755 });
    assert_eq!(wide.status, Status::Fail);
    assert!(wide.fix.unwrap().contains("chmod 700 /s"));
    assert_eq!(state(&Node::Missing).status, Status::Warn);
    assert_eq!(state(&Node::File { mode: 0o600 }).status, Status::Fail);
    assert_eq!(dir(DirKind::Config, Ok(path), None, &Node::Dir { mode: 0o755 }).status, Status::Ok);
    assert_eq!(dir(DirKind::State, Err("no home"), None, &Node::Missing).status, Status::Fail);
}

#[test]
fn dir_names_the_override() {
    let c = dir(DirKind::Config, Ok(Path::new("/c")), Some("LOBSTAH_CONFIG_DIR"), &Node::Dir { mode: 0o700 });
    assert_eq!(c.detail, "/c (from LOBSTAH_CONFIG_DIR)");
}

#[test]
fn tmux_versions_parse() {
    assert_eq!(tmux_version("tmux 3.4"), Some((3, 4)));
    assert_eq!(tmux_version("tmux 3.3a"), Some((3, 3)));
    assert_eq!(tmux_version("tmux next-3.5"), Some((3, 5)));
    assert_eq!(tmux_version("tmux 10.1"), Some((10, 1)));
    assert_eq!(tmux_version("tmux master"), None);
    assert_eq!(tmux_version(""), None);
}

#[test]
fn tmux_check_rules() {
    assert_eq!(tmux(&Tool { path: None, run: Run::NotRun }).status, Status::Fail);
    assert_eq!(tmux(&tool(Run::Out("tmux 3.2".into()))).status, Status::Ok);
    assert_eq!(tmux(&tool(Run::Out("tmux 3.1c".into()))).status, Status::Warn);
    assert_eq!(tmux(&tool(Run::Out("tmux 2.9".into()))).status, Status::Warn);
    assert_eq!(tmux(&tool(Run::Out("tmux master".into()))).status, Status::Warn);
    assert_eq!(tmux(&tool(Run::Timeout)).status, Status::Warn);
    assert_eq!(tmux(&tool(Run::Failed("x".into()))).status, Status::Warn);
}

#[test]
fn claude_check_rules() {
    assert_eq!(claude(&Tool { path: None, run: Run::NotRun }).status, Status::Fail);
    assert_eq!(claude(&tool(Run::Out("2.1.0 (Claude Code)".into()))).status, Status::Ok);
    assert_eq!(claude(&tool(Run::Out(String::new()))).status, Status::Warn);
    assert_eq!(claude(&tool(Run::Timeout)).status, Status::Warn);
    assert_eq!(claude(&tool(Run::Failed("boom".into()))).status, Status::Warn);
}

#[test]
fn daemon_check_rules() {
    let s = Path::new("/s/lobstah.sock");
    let down = daemon(Ok(s), &Ping::Down("refused".into()), "1.0.0");
    assert_eq!((down.status, down.fix.as_deref()), (Status::Fail, Some("run `lobstah setup`")));
    assert_eq!(daemon(Ok(s), &Ping::Answer(Some("1.0.0".into())), "1.0.0").status, Status::Ok);
    let old = daemon(Ok(s), &Ping::Answer(Some("0.9.0".into())), "1.0.0");
    assert_eq!((old.status, old.fix.as_deref()), (Status::Warn, Some("restart the daemon")));
    assert_eq!(daemon(Ok(s), &Ping::Answer(None), "1.0.0").status, Status::Ok);
    assert_eq!(daemon(Err("too long"), &Ping::Down("x".into()), "1.0.0").status, Status::Fail);
}

#[test]
fn database_needs_the_daemon() {
    let at = Some(Path::new("/s/state.db"));
    assert_eq!(database(&Node::File { mode: 0o600 }, at, false).status, Status::Skip);
    assert_eq!(database(&Node::File { mode: 0o600 }, at, true).status, Status::Ok);
    assert_eq!(database(&Node::Missing, at, true).status, Status::Warn);
}

#[test]
fn tmux_server_rules() {
    assert_eq!(tmux_server("lobstah", false, &Sessions::NotRun).status, Status::Skip);
    let none = tmux_server("lobstah", true, &Sessions::Count(0));
    assert_eq!((none.status, none.detail.as_str()), (Status::Ok, "socket lobstah, 0 sessions"));
    assert!(tmux_server("lobstah", true, &Sessions::Count(3)).detail.contains("3 sessions"));
    assert!(tmux_server("lobstah", true, &Sessions::Count(1)).detail.ends_with("1 session"));
    assert_eq!(tmux_server("lobstah", true, &Sessions::Error("bad".into())).status, Status::Warn);
}

#[test]
fn settings_rules() {
    let exe = Some(Path::new("/opt/lobstah"));
    let good = Ok(place(doc(0o600, &hooks_for("/opt/lobstah"))));
    assert_eq!(claude_settings(&good, exe).status, Status::Ok);
    let other = claude_settings(&Ok(place(doc(0o600, &hooks_for("/else/lobstah")))), exe);
    assert_eq!((other.status, other.fix.as_deref()), (Status::Warn, Some("restart the daemon")));
    let wide = claude_settings(&Ok(place(doc(0o644, &hooks_for("/opt/lobstah")))), exe);
    assert_eq!(wide.status, Status::Warn);
    assert!(wide.fix.unwrap().starts_with("run `chmod 600"));
    assert_eq!(claude_settings(&Ok(place(doc(0o600, "not json"))), exe).status, Status::Warn);
    let missing = Doc { node: Node::Missing, text: None };
    assert_eq!(claude_settings(&Ok(place(missing)), exe).status, Status::Warn);
    assert_eq!(claude_settings(&good, None).status, Status::Skip);
    assert_eq!(claude_settings(&Err("no home".into()), exe).status, Status::Skip);
}

#[test]
fn settings_detail_never_holds_the_text() {
    let c = claude_settings(&Ok(place(doc(0o600, "SECRET-MARKER"))), Some(Path::new("/o")));
    assert!(!c.detail.contains("SECRET-MARKER"), "{}", c.detail);
}

#[test]
fn tmux_options_rules() {
    let exe = Some(Path::new("/opt/lobstah"));
    let text = "bind-key D display-popup \"/opt/lobstah done --current\"";
    assert_eq!(tmux_options(&Ok(place(doc(0o600, text))), exe).status, Status::Ok);
    assert_eq!(tmux_options(&Ok(place(doc(0o600, "bind /else/lobstah"))), exe).status, Status::Warn);
    assert_eq!(tmux_options(&Ok(place(doc(0o644, text))), exe).status, Status::Warn);
    let missing = Doc { node: Node::Missing, text: None };
    assert_eq!(tmux_options(&Ok(place(missing)), exe).status, Status::Warn);
    assert_eq!(tmux_options(&Ok(place(doc(0o600, text))), None).status, Status::Skip);
}

#[test]
fn service_rules() {
    let exe = Some(Path::new("/opt/lobstah"));
    assert_eq!(service(&Ok(place(doc(0o644, "ExecStart=\"/opt/lobstah\" daemon"))), exe).status, Status::Ok);
    let other = service(&Ok(place(doc(0o644, "ExecStart=\"/else/lobstah\" daemon"))), exe);
    assert_eq!((other.status, other.fix.as_deref()), (Status::Warn, Some("run `lobstah setup`")));
    let missing = Doc { node: Node::Missing, text: None };
    let c = service(&Ok(place(missing)), exe);
    assert_eq!((c.status, c.fix.as_deref()), (Status::Warn, Some("run `lobstah setup`")));
    assert_eq!(service(&Err("no home".into()), exe).status, Status::Skip);
}

#[test]
fn path_shadow_rules() {
    let exe = Some(Path::new("/a/lobstah"));
    assert_eq!(path_shadow(None, exe).status, Status::Ok);
    assert_eq!(path_shadow(Some(Path::new("/a/lobstah")), exe).status, Status::Ok);
    let c = path_shadow(Some(Path::new("/b/lobstah")), exe);
    assert_eq!(c.status, Status::Warn);
    assert!(c.detail.contains("/b/lobstah") && c.detail.contains("/a/lobstah"), "{}", c.detail);
    assert_eq!(path_shadow(None, None).status, Status::Skip);
}

#[test]
fn telegram_is_skipped() {
    assert_eq!(telegram().status, Status::Skip);
}

#[test]
fn a_state_dir_is_ok_only_at_exactly_0700() {
    let state = |mode: u32| dir(DirKind::State, Ok(Path::new("/s")), None, &Node::Dir { mode }).status;
    assert_eq!(state(0o700), Status::Ok);
    for mode in [0o500, 0o600, 0o300, 0o755, 0o770, 0o000] {
        assert_eq!(state(mode), Status::Fail, "{mode:04o}");
    }
}

#[test]
fn a_wrong_mode_and_wrong_content_name_both_fixes() {
    let exe = Some(Path::new("/opt/lobstah"));
    let both = claude_settings(&Ok(place(doc(0o644, &hooks_for("/else/lobstah")))), exe);
    let fix = both.fix.unwrap();
    assert!(fix.contains("chmod 600") && fix.contains("restart the daemon"), "{fix}");
    let both = tmux_options(&Ok(place(doc(0o644, "bind /else/lobstah"))), exe);
    let fix = both.fix.unwrap();
    assert!(fix.contains("chmod 600") && fix.contains("restart the daemon"), "{fix}");
}

#[test]
fn the_database_is_skipped_when_the_state_dir_is_unknown() {
    let c = database(&Node::Missing, None, true);
    assert_eq!((c.status, c.detail.as_str()), (Status::Skip, "the state dir is unknown"));
}
