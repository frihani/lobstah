use std::fs;
use std::path::Path;

use super::*;
use crate::testdir::TestDir;

fn write(root: &Path, name: &str, body: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn names(pairs: &[(String, String)]) -> Vec<&str> {
    pairs.iter().map(|(n, _)| n.as_str()).collect()
}

fn days() -> Vec<String> {
    vec!["2026-09-07".to_owned(), "2026-09-06".to_owned()]
}

#[test]
fn the_root_comes_from_the_environment_then_the_key_then_the_config_dir() {
    let cfg = Agent { workspace: Some("~/from-key".to_owned()), ..Agent::default() };
    let dir = Path::new("/cfg");
    assert_eq!(workspace_root(&cfg, Some("/env/ws/"), Some("/h"), dir), Some(PathBuf::from("/env/ws")));
    assert_eq!(workspace_root(&cfg, Some(""), Some("/h"), dir), Some(PathBuf::from("/h/from-key")));
    assert_eq!(workspace_root(&Agent::default(), None, Some("/h"), dir), Some(PathBuf::from("/cfg/workspace")));
    assert_eq!(workspace_root(&cfg, None, None, dir), None);
    assert_eq!(workspace_root(&cfg, Some("~"), Some("/h"), dir), Some(PathBuf::from("/h")));
}

#[test]
fn files_are_read_in_budget_order_and_a_missing_one_is_left_out() {
    let t = TestDir::new();
    write(&t.0, "SOUL.md", "Be direct.");
    write(&t.0, "IDENTITY.md", "- Name: Test");
    write(&t.0, "memory/2026-09-06.md", "Old note.");
    let got = read_files(&Agent::default(), &t.0, &days());
    assert_eq!(names(&got), ["IDENTITY.md", "SOUL.md", "memory/2026-09-06.md"]);
    assert_eq!(got[1].1, "Be direct.");
}

#[test]
fn an_absent_root_gives_no_files() {
    let t = TestDir::new();
    assert!(read_files(&Agent::default(), &t.0.join("absent"), &days()).is_empty());
}

#[test]
fn a_name_that_leaves_the_root_reads_as_missing() {
    let t = TestDir::new();
    write(&t.0, "outside.md", "secret text");
    let root = t.0.join("ws");
    fs::create_dir_all(&root).unwrap();
    assert_eq!(read_one(&root, "../outside.md", 1000), None);
    assert_eq!(read_one(&root, "memory/../../outside.md", 1000), None);
    assert_eq!(read_one(&root, t.0.join("outside.md").to_str().unwrap(), 1000), None);
    let odd = vec!["../outside".to_owned()];
    assert!(read_files(&Agent::default(), &root, &odd).is_empty());
}

#[cfg(unix)]
#[test]
fn a_link_that_points_outside_the_root_is_followed_as_in_go() {
    let t = TestDir::new();
    write(&t.0, "outside.md", "secret text");
    let root = t.0.join("ws");
    fs::create_dir_all(root.join("memory")).unwrap();
    std::os::unix::fs::symlink(t.0.join("outside.md"), root.join("SOUL.md")).unwrap();
    write(&root, "real.md", "inside");
    std::os::unix::fs::symlink(root.join("real.md"), root.join("IDENTITY.md")).unwrap();
    let got = read_files(&Agent::default(), &root, &days());
    assert_eq!(names(&got), ["IDENTITY.md", "SOUL.md"]);
    assert_eq!((got[0].1.as_str(), got[1].1.as_str()), ("inside", "secret text"));
}

#[test]
fn a_folder_in_the_place_of_a_file_reads_as_missing() {
    let t = TestDir::new();
    fs::create_dir_all(t.0.join("SOUL.md")).unwrap();
    assert_eq!(read_one(&t.0, "SOUL.md", 1000), None);
}

#[test]
fn a_read_stops_at_the_budget_plus_the_margin() {
    let t = TestDir::new();
    let cfg = Agent { bootstrap_max_chars: 10, user_max_chars: 5, bootstrap_total_max_chars: 20, ..Agent::default() };
    write(&t.0, "SOUL.md", &"s".repeat(1000));
    write(&t.0, "USER.md", &"u".repeat(1000));
    let got = read_files(&cfg, &t.0, &[]);
    assert_eq!(got[0].1.len(), 10 * BYTES_PER_CHAR + MARGIN);
    assert_eq!(got[1].1.len(), 5 * BYTES_PER_CHAR + MARGIN);
}

#[test]
fn a_cut_inside_a_multibyte_character_does_not_fail() {
    let t = TestDir::new();
    let cfg = Agent { bootstrap_max_chars: 1, bootstrap_total_max_chars: 1, ..Agent::default() };
    write(&t.0, "SOUL.md", &"\u{20ac}".repeat(100));
    let got = read_files(&cfg, &t.0, &[]);
    assert!(got[0].1.starts_with('\u{20ac}'));
}

#[test]
fn the_files_feed_the_snapshot() {
    let t = TestDir::new();
    write(&t.0, "SOUL.md", "Be direct.");
    let root = t.0.to_str().unwrap();
    let cfg = Agent::default();
    let files = read_files(&cfg, &t.0, &days());
    let req = agent::Request {
        config: &cfg,
        root,
        root_is_dir: t.0.is_dir(),
        session: agent::Session::default(),
        days: &days(),
        files: &files,
    };
    let snap = agent::render(&req);
    assert!(snap.text.contains("## Persona\nBe direct.\n"));
    assert!(snap.text.contains(&format!("(IDENTITY.md is missing from {root})")));
}
