use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::maintain_cmd::link_scan::{graph, normalise, strip_code, targets, topic_of, wikilinks};
use crate::maintain_cmd::links_phase::links;
use crate::testdir::TestDir;

fn put(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn doc(path: &str, text: &str) -> (String, String) {
    (path.to_owned(), text.to_owned())
}

#[test]
fn a_wikilink_has_a_narrow_target_class_and_a_length_cap() {
    assert_eq!(wikilinks("see [[Alpha]] and [[beta gamma]], [[a.b_c-d/e]]"), ["Alpha", "beta gamma", "a.b_c-d/e"]);
    assert_eq!(wikilinks("[[ spaced]] [[-dash]] [[a]b]] [[]] [[x"), Vec::<&str>::new());
    assert_eq!(wikilinks("[[[nested]]"), ["nested"]);
    assert_eq!(wikilinks("![img](a.png) [[a]][[b]]"), ["a", "b"]);
    let longest = format!("[[{}]]", "a".repeat(121));
    let too_long = format!("[[{}]]", "a".repeat(122));
    assert_eq!(wikilinks(&longest).len(), 1);
    assert!(wikilinks(&too_long).is_empty());
    assert_eq!(wikilinks("[[caf\u{e9}]]"), Vec::<&str>::new());
}

#[test]
fn code_spans_and_fences_are_blanked_before_links_are_read() {
    let text = "a `[[inline]]` b\n```\n[[fenced]]\n```\n[[real]] ``` [[open]]";
    let got = strip_code(text);
    assert_eq!(got.len(), text.len());
    assert_eq!(wikilinks(&got), ["real", "open"]);
    assert_eq!(wikilinks(&strip_code("`one\n[[kept]]` two`")), ["kept"]);
    assert_eq!(strip_code("caf\u{e9} `x`"), "caf\u{e9}    ");
}

#[test]
fn a_target_is_lowercased_trimmed_and_joined_by_hyphens() {
    assert_eq!(normalise("  My  Target\tName "), "my-target-name");
    assert_eq!(normalise("   "), "");
}

#[test]
fn the_date_prefix_comes_off_a_folder_name() {
    assert_eq!(topic_of("04-05_06_plan-it"), "plan-it");
    assert_eq!(topic_of("done_04-05_06_plan-it"), "plan-it");
    assert_eq!(topic_of("living_04-05_06_plan-it"), "plan-it");
    assert_eq!(topic_of("plan-it"), "plan-it");
    assert_eq!(topic_of("4-05_06_plan-it"), "4-05_06_plan-it");
    assert_eq!(topic_of("04-05_06_"), "");
}

fn folder(name: &str) -> (String, String) {
    (name.to_owned(), format!("/t/{name}"))
}

#[test]
fn a_full_name_always_resolves_and_a_topic_never_replaces_a_taken_key() {
    let got = targets(&[folder("04-05_06_plan"), folder("done_01-02_03_plan"), folder("plan")]);
    assert_eq!(got["04-05_06_plan"], "/t/04-05_06_plan");
    assert_eq!(got["plan"], "/t/plan", "a later full name replaces a topic key");
    let got = targets(&[folder("plan"), folder("done_01-02_03_plan")]);
    assert_eq!(got["plan"], "/t/plan", "a topic does not replace a taken key");
    assert_eq!(targets(&[folder("04-05_06_")]).len(), 1);
}

#[test]
fn the_graph_counts_pairs_dangling_and_the_top_targets() {
    let known: BTreeMap<String, String> = targets(&[folder("04-05_06_plan")]);
    let docs = [
        doc("/a.md", "[[Plan]] [[plan]] [[Ghost]] [[ghost]] [[other]]"),
        doc("/b.md", "[[ghost]] [[other]] [[04-05_06_plan]]"),
        doc("/c.md", "[[ghost]] `[[hidden]]`"),
    ];
    let g = graph(&docs, &known);
    assert_eq!(g.targets, 2);
    assert_eq!(g.links, 7, "one link is one file and target pair");
    assert_eq!(g.dangling, 5);
    assert_eq!(g.top, [("ghost".to_owned(), 3, "/a.md".to_owned()), ("other".to_owned(), 2, "/a.md".to_owned())]);
}

#[test]
fn only_the_ten_most_written_dangling_targets_are_listed_most_first_then_by_name() {
    let text = (0..12).map(|i| format!("[[t{i:02}]]")).collect::<Vec<_>>().join(" ");
    let g = graph(&[doc("/a.md", &text), doc("/b.md", "[[t11]]")], &BTreeMap::new());
    assert_eq!(g.dangling, 13);
    assert_eq!(g.top.len(), 10);
    assert_eq!(g.top[0], ("t11".to_owned(), 2, "/a.md".to_owned()));
    assert_eq!(g.top[9].0, "t08");
}

fn tree() -> (TestDir, TestDir) {
    let tasks = TestDir::new();
    let agent = TestDir::new();
    put(&tasks.0, "04-05_06_plan/task.md", "[[Memory Note]] [[nowhere]] [[plan]]");
    put(&tasks.0, "04-05_06_plan/deep/skip.md", "[[deep]]");
    put(&tasks.0, "04-05_06_plan/notes.txt", "[[txt]]");
    put(&tasks.0, ".hidden/task.md", "[[hidden]]");
    put(&tasks.0, "loose.md", "[[loose]]");
    put(&agent.0, "MEMORY.md", "[[nowhere]]");
    put(&agent.0, "memory/2026-01-01.md", "[[nowhere]] [[04-05_06_plan]]");
    put(&agent.0, "memory/sub/x.md", "[[sub]]");
    (tasks, agent)
}

#[test]
fn the_phase_reads_task_folders_and_the_agent_workspace_and_its_memory_folder_only() {
    let (tasks, agent) = tree();
    let got = links(Some(&tasks.0), Some(&agent.0), false).unwrap();
    assert!(!got.skipped);
    assert_eq!(got.summary, "6 references across 2 resolvable targets, 4 dangling");
    let [first, second] = got.findings.as_slice() else { panic!("{:?}", got.findings) };
    assert_eq!(first.title, "nowhere");
    assert_eq!(first.detail, "referenced 3 times, resolves nowhere");
    assert_eq!(first.path, tasks.0.join("04-05_06_plan/task.md").to_string_lossy());
    assert_eq!((second.title.as_str(), second.detail.as_str()), ("memory-note", "referenced 1 time, resolves nowhere"));
}

#[test]
fn a_dry_run_reads_nothing_writes_nothing_and_is_skipped() {
    let (tasks, agent) = tree();
    let before = fs::read_dir(&tasks.0).unwrap().count() + fs::read_dir(&agent.0).unwrap().count();
    let got = links(Some(&tasks.0), Some(&agent.0), true).unwrap();
    assert_eq!((got.skipped, got.summary.as_str(), got.findings.len()), (true, "would rebuild the link graph", 0));
    let missing = TestDir::new().0.join("missing");
    assert!(links(Some(&missing), None, true).unwrap().skipped);
    assert_eq!(fs::read_dir(&tasks.0).unwrap().count() + fs::read_dir(&agent.0).unwrap().count(), before);
}

#[test]
fn a_missing_root_or_workspace_gives_an_empty_graph_not_an_error() {
    let none = links(None, None, false).unwrap();
    assert_eq!(none.summary, "0 references across 0 resolvable targets, 0 dangling");
    let missing = TestDir::new().0.join("missing");
    let got = links(Some(&missing), Some(&missing), false).unwrap();
    assert_eq!(got.summary, "0 references across 0 resolvable targets, 0 dangling");
}

#[test]
fn a_symlinked_document_and_a_fifo_named_md_are_not_read() {
    let outside = TestDir::new();
    put(&outside.0, "secret.md", "[[leaked-target]]");
    let tasks = TestDir::new();
    put(&tasks.0, "plan/task.md", "[[seen]]");
    std::os::unix::fs::symlink(outside.0.join("secret.md"), tasks.0.join("plan/link.md")).unwrap();
    // mkfifoat is missing on macOS and a socket path can pass its length limit there.
    #[cfg(target_os = "linux")]
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        tasks.0.join("plan/pipe.md"),
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )
    .unwrap();
    fs::create_dir_all(tasks.0.join("plan/dir.md")).unwrap();
    let got = links(Some(&tasks.0), None, false).unwrap();
    let titles: Vec<&str> = got.findings.iter().map(|f| f.title.as_str()).collect();
    assert_eq!(titles, ["seen"]);
}
