use super::super::grep_tree;
use super::*;
use crate::output::sink::Sink;
use crate::testdir::TestDir;
use std::os::unix::fs::symlink;

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn terms(q: &str) -> Vec<String> {
    q.to_lowercase().split_whitespace().map(str::to_owned).collect()
}

fn printed(root: Option<&Path>, query: &str, limit: usize) -> Result<String, String> {
    let out = Sink::default();
    grep_tree(root, query, limit, &mut &out).map_err(|e| e.to_string())?;
    Ok(out.text())
}

fn tree() -> TestDir {
    let dir = TestDir::new();
    put(&dir.0, "a-retry/notes.md", "plain words\n");
    put(&dir.0, "b-both/x.md", "retry only\n  Retry   TIMEOUT here \n");
    put(&dir.0, "c-none/x.md", "nothing\n");
    put(&dir.0, "d-one/x.md", "the timeout\n");
    dir
}

#[test]
fn folders_sort_by_hits_then_name_and_empty_ones_drop() {
    let dir = tree();
    let got = scan(&dir.0, &terms("retry timeout"), 10).unwrap();
    let rows: Vec<(&str, &str, usize)> = got.iter().map(|f| (&*f.folder, &*f.line, f.hits)).collect();
    assert_eq!(rows, [("b-both", "Retry TIMEOUT here", 2), ("a-retry", "", 1), ("d-one", "the timeout", 1)]);
}

#[test]
fn the_output_has_the_folder_the_line_and_the_path() {
    let dir = tree();
    let got = printed(Some(&dir.0), "Retry TIMEOUT", 1).unwrap();
    let want =
        format!("folder     b-both\n           Retry TIMEOUT here\n           {}\n", dir.0.join("b-both").display());
    assert_eq!(got, want);
}

#[test]
fn limit_cuts_the_list() {
    let dir = tree();
    assert_eq!(scan(&dir.0, &terms("retry timeout"), 2).unwrap().len(), 2);
}

#[test]
fn hidden_folders_are_skipped() {
    let dir = tree();
    put(&dir.0, ".hidden/x.md", "retry timeout\n");
    let got = scan(&dir.0, &terms("retry timeout"), 10).unwrap();
    assert!(got.iter().all(|f| f.folder != ".hidden"));
}

#[test]
fn a_symlink_to_an_outside_file_or_folder_is_not_read() {
    let dir = TestDir::new();
    let outside = TestDir::new();
    put(&outside.0, "secret.md", "zebra zebra\n");
    put(&outside.0, "other/x.md", "zebra\n");
    put(&dir.0, "task/note.md", "nothing\n");
    symlink(outside.0.join("secret.md"), dir.0.join("task/link.md")).unwrap();
    symlink(outside.0.join("other"), dir.0.join("linked")).unwrap();
    assert!(scan(&dir.0, &terms("zebra"), 10).unwrap().is_empty());
}

#[test]
fn a_file_over_1_mib_is_skipped() {
    let dir = TestDir::new();
    let big = format!("{}\nzebra\n", "x".repeat(1 << 20));
    put(&dir.0, "task/big.md", &big);
    assert!(scan(&dir.0, &terms("zebra"), 10).unwrap().is_empty());
}

#[test]
fn escape_sequences_and_long_lines_are_made_safe() {
    let dir = TestDir::new();
    let long = format!("zebra {}", "é".repeat(300));
    put(&dir.0, "task/n.md", "zebra \u{1b}]0;owned\u{7}\u{1b}[31mred\u{1b}[0m\u{8}x\n");
    let first = scan(&dir.0, &terms("zebra"), 10).unwrap();
    assert_eq!(first[0].line, "zebra redx");
    put(&dir.0, "task/n.md", &format!("{long}\n"));
    let cut = scan(&dir.0, &terms("zebra"), 10).unwrap();
    assert_eq!(cut[0].line.chars().count(), 200 + 4);
    assert!(cut[0].line.ends_with(" ..."));
}

#[test]
fn a_control_character_in_a_folder_name_does_not_reach_the_output() {
    let dir = TestDir::new();
    put(&dir.0, "zebra\u{1b}[2J/x.md", "nothing\n");
    let got = printed(Some(&dir.0), "zebra", 10).unwrap();
    assert!(!got.contains('\u{1b}'), "{got:?}");
}

#[test]
fn the_three_messages() {
    let dir = tree();
    assert_eq!(printed(None, "a", 10).unwrap_err(), "find: no task directory configured");
    assert_eq!(printed(Some(Path::new("")), "a", 10).unwrap_err(), "find: no task directory configured");
    assert_eq!(printed(Some(&dir.0), "   ", 10).unwrap_err(), "find: nothing to search for");
    assert_eq!(printed(Some(&dir.0), "qqq", 10).unwrap(), "nothing matched \"qqq\" in the task tree\n");
}

#[test]
fn a_bidi_override_in_the_best_line_does_not_reach_the_output() {
    let dir = TestDir::new();
    put(&dir.0, "task/n.md", "zebra \u{202e}evil \u{2066}x\u{2069}\n");
    let text = printed(Some(&dir.0), "zebra", 10).unwrap();
    assert!(text.contains("zebra"), "{text}");
    assert!(!text.chars().any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')), "{text:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_fifo_named_md_is_skipped_and_does_not_block() {
    let dir = TestDir::new();
    put(&dir.0, "task/n.md", "nothing\n");
    rustix::fs::mkfifoat(rustix::fs::CWD, dir.0.join("task/x.md"), rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR)
        .unwrap();
    assert!(scan(&dir.0, &terms("zebra"), 10).unwrap().is_empty());
}
