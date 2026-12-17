use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::*;
use crate::testdir::TestDir;

const NAMES: [&str; 4] = ["AGENTS.md", "IDENTITY.md", "SOUL.md", "USER.md"];

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn go(root: &Path, mode: Mode) -> String {
    let mut out = Vec::new(); // no-mut: apply writes into it
    apply(&mut out, root, "memory", &TEMPLATES, mode).unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn a_fresh_folder_gets_all_four_files_with_their_bytes_and_modes() {
    let t = TestDir::new();
    let root = t.0.join("ws");
    let out = go(&root, Mode::Apply);
    for (name, body) in TEMPLATES {
        assert_eq!(fs::read(root.join(name)).unwrap(), body.as_bytes(), "{name}");
        assert_eq!(mode(&root.join(name)), 0o600, "{name}");
        assert!(out.contains(&format!("  wrote {}\n", root.join(name).display())), "{out}");
    }
    assert_eq!(TEMPLATES.map(|(n, _)| n), NAMES);
    assert_eq!(mode(&root.join("memory")), 0o700);
    assert_eq!(mode(&root), 0o700);
    assert!(!root.join("BOOTSTRAP.md").exists());
}

#[test]
fn an_existing_file_is_left_byte_for_byte_and_the_rest_are_written() {
    let t = TestDir::new();
    fs::write(t.0.join("SOUL.md"), b"mine\xff\n").unwrap();
    let out = go(&t.0, Mode::Apply);
    assert_eq!(fs::read(t.0.join("SOUL.md")).unwrap(), b"mine\xff\n");
    assert!(!out.contains("SOUL.md"), "{out}");
    assert_eq!(out.lines().count(), 3);
    assert!(t.0.join("USER.md").is_file());
}

#[test]
fn a_second_run_changes_nothing_and_prints_nothing() {
    let t = TestDir::new();
    go(&t.0, Mode::Apply);
    let before: Vec<Vec<u8>> = NAMES.iter().map(|n| fs::read(t.0.join(n)).unwrap()).collect();
    fs::write(t.0.join("USER.md"), "edited").unwrap();
    assert_eq!(go(&t.0, Mode::Apply), "");
    assert_eq!(fs::read(t.0.join("AGENTS.md")).unwrap(), before[0]);
    assert_eq!(fs::read_to_string(t.0.join("USER.md")).unwrap(), "edited");
}

#[test]
fn a_dry_run_writes_nothing_and_lists_each_file() {
    let t = TestDir::new();
    let root = t.0.join("ws");
    let out = go(&root, Mode::DryRun);
    assert!(!root.exists());
    assert_eq!(out.lines().count(), 4);
    assert!(out.contains(&format!("  would write {}\n", root.join("USER.md").display())), "{out}");
}

#[test]
fn a_failed_write_reports_the_path() {
    let t = TestDir::new();
    fs::create_dir(t.0.join("memory")).unwrap();
    fs::set_permissions(&t.0, fs::Permissions::from_mode(0o500)).unwrap();
    let err = seed(&t.0, "memory", &TEMPLATES);
    fs::set_permissions(&t.0, fs::Permissions::from_mode(0o700)).unwrap();
    let e = err.unwrap_err();
    assert!(e.starts_with("write "), "{e}");
}

#[test]
fn the_agent_files_are_written_with_no_memory_folder_and_never_overwritten() {
    let t = TestDir::new();
    let dir = t.0.join(".claude/agents");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("lead.md"), "mine").unwrap();
    let mut out = Vec::new(); // no-mut: apply writes into it
    apply(&mut out, &dir, "", &AGENTS, Mode::Apply).unwrap();
    assert_eq!(fs::read_to_string(dir.join("lead.md")).unwrap(), "mine");
    assert_eq!(fs::read_to_string(dir.join("worker.md")).unwrap(), AGENTS[1].1);
    assert!(dir.join("reviewer.md").is_file());
    assert!(!dir.join("memory").exists());
    assert_eq!(String::from_utf8(out).unwrap().lines().count(), 2);
}

#[test]
fn the_lead_file_names_no_model_so_the_launch_model_plans() {
    assert!(!AGENTS[0].1.lines().any(|l| l.starts_with("model:")));
}

fn order(mode: Mode) -> Vec<String> {
    let mut out: Vec<u8> = Vec::new(); // no-mut: both closures write to it
    around(
        &mut out,
        mode,
        |o, _| output::line(o, "  would write seed").unwrap(),
        |o| output::line(o, "dry run: header").unwrap(),
    );
    String::from_utf8(out).unwrap().lines().map(str::to_owned).collect()
}

#[test]
fn a_dry_run_prints_the_seed_lines_after_the_plan_and_a_real_run_before() {
    assert_eq!(order(Mode::DryRun), ["dry run: header", "  would write seed"]);
    assert_eq!(order(Mode::Apply), ["  would write seed", "dry run: header"]);
}
