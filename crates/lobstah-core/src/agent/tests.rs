//! Ports of the Go cases in `internal/agent/agent_test.go`, plus the budget edges.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::*;

const ROOT: &str = "/ws";

fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items.iter().map(|(n, t)| ((*n).to_owned(), (*t).to_owned())).collect()
}

fn days() -> Vec<String> {
    vec!["2026-09-07".to_owned(), "2026-09-06".to_owned()]
}

fn run_with(config: &Agent, files: &[(&str, &str)], session: Session<'_>) -> Snapshot {
    let files = pairs(files);
    let days = days();
    render(&Request { config, root: ROOT, root_is_dir: true, session, days: &days, files: &files })
}

fn run(config: &Agent, files: &[(&str, &str)]) -> Snapshot {
    run_with(config, files, Session::default())
}

fn account<'a>(snap: &'a Snapshot, name: &str) -> Option<&'a FileAccount> {
    snap.files.iter().find(|f| f.name == name)
}

fn at(text: &str, needle: &str) -> usize {
    text.find(needle).unwrap_or(usize::MAX)
}

fn x(n: usize) -> String {
    "x".repeat(n)
}

#[test]
fn the_sections_come_in_the_go_order() {
    let all = [
        ("IDENTITY.md", "- Name: Lobstah"),
        ("SOUL.md", "Be direct."),
        ("USER.md", "- Lead with the answer."),
        ("AGENTS.md", "Notes live in the task folder."),
        ("MEMORY.md", "Came online."),
        ("memory/2026-09-07.md", "Shipped."),
        ("memory/2026-09-06.md", "Specced."),
    ];
    let snap = run(&Agent::default(), &all);
    assert!(snap.text.starts_with(BEGIN_MARKER) && snap.text.ends_with(END_MARKER));
    let order = [
        "## Runtime",
        "## Lobstah",
        "## Identity",
        "## Persona",
        "## User",
        "## Workspace conventions",
        "## Long-term memory",
        "## Recent daily memory",
        "### 2026-09-07",
        "### 2026-09-06",
    ];
    let places: Vec<usize> = order.iter().map(|h| at(&snap.text, h)).collect();
    assert!(places.iter().all(|p| *p != usize::MAX), "a heading is missing: {places:?}");
    assert!(places.windows(2).all(|w| w[0] < w[1]), "out of order: {places:?}");
}

#[test]
fn no_root_or_no_folder_renders_nothing() {
    let config = Agent::default();
    let none =
        Request { config: &config, root: "", root_is_dir: true, session: Session::default(), days: &[], files: &[] };
    assert_eq!(render(&none).text, "");
    let absent = Request { root: ROOT, root_is_dir: false, ..none };
    assert_eq!(render(&absent).text, "");
}

#[test]
fn missing_required_files_are_named_and_optional_ones_are_left_out() {
    let snap = run(&Agent::default(), &[("IDENTITY.md", "- Name: Lobstah")]);
    for want in
        ["## Persona\n(SOUL.md is missing from /ws)", "## Workspace conventions\n(AGENTS.md is missing from /ws)"]
    {
        assert!(snap.text.contains(want), "{want}");
    }
    assert!(!snap.text.contains("## User") && !snap.text.contains("## Long-term memory"));
    assert!(!snap.text.contains("## Truncated"));
    assert!(account(&snap, "SOUL.md").is_some_and(|f| f.missing));
}

#[test]
fn a_blank_file_counts_as_missing() {
    let snap = run(&Agent::default(), &[("SOUL.md", " \n\t ")]);
    assert!(snap.text.contains("(SOUL.md is missing from /ws)"));
}

#[test]
fn long_term_memory_can_be_turned_off() {
    let config = Agent { long_term_memory: false, ..Agent::default() };
    let snap = run(&config, &[("MEMORY.md", "Came online.")]);
    assert!(!snap.text.contains("Came online"));
    assert!(account(&snap, "MEMORY.md").is_none());
    assert!(wanted(&config, &days()).iter().all(|w| w.name != "MEMORY.md"));
}

#[test]
fn truncation_is_reported_and_names_the_file() {
    let config = Agent { bootstrap_max_chars: 100, ..Agent::default() };
    let long = x(500);
    let snap = run(&config, &[("USER.md", long.as_str())]);
    assert!(snap.text.contains("## Truncated\nThese files did not fit"));
    assert!(snap.text.contains("\n/ws/USER.md\n"));
    let f = account(&snap, "USER.md");
    assert_eq!(f.map(|f| (f.truncated, f.injected, f.raw)), Some((true, 100, 500)));
}

#[test]
fn the_total_budget_is_spent_from_the_top() {
    let config = Agent { bootstrap_max_chars: 5000, bootstrap_total_max_chars: 200, ..Agent::default() };
    let (s, m) = ("s".repeat(5000), "m".repeat(5000));
    let snap = run(&config, &[("IDENTITY.md", "- Name: Lobstah"), ("SOUL.md", &s), ("MEMORY.md", &m)]);
    assert!(snap.text.contains("- Name: Lobstah"));
    assert!(!snap.text.contains(&"m".repeat(100)));
    assert!(snap.text.contains("## Truncated"));
    assert_eq!(account(&snap, "SOUL.md").map(|f| f.injected), Some(185));
    assert_eq!(account(&snap, "MEMORY.md").map(|f| (f.injected, f.truncated)), Some((0, true)));
}

#[test]
fn the_user_file_has_a_tighter_cap() {
    let config = Agent::default();
    let (u, a) = ("u".repeat(6000), "a".repeat(6000));
    let snap = run(&config, &[("USER.md", &u), ("AGENTS.md", &a)]);
    assert_eq!(account(&snap, "USER.md").map(|f| (f.injected, f.truncated)), Some((4000, true)));
    assert_eq!(account(&snap, "AGENTS.md").map(|f| (f.injected, f.truncated)), Some((6000, false)));
}

#[test]
fn the_per_file_budget_edge() {
    let config = Agent { bootstrap_max_chars: 50, ..Agent::default() };
    let at_limit = run(&config, &[("SOUL.md", &x(50))]);
    assert_eq!(account(&at_limit, "SOUL.md").map(|f| (f.injected, f.truncated)), Some((50, false)));
    assert!(!at_limit.text.contains("## Truncated"));
    let over = run(&config, &[("SOUL.md", &x(51))]);
    assert_eq!(account(&over, "SOUL.md").map(|f| (f.injected, f.truncated)), Some((50, true)));
}

#[test]
fn the_user_budget_edge() {
    let config = Agent { bootstrap_max_chars: 50, user_max_chars: 10, ..Agent::default() };
    let at_limit = run(&config, &[("USER.md", &x(10))]);
    assert_eq!(account(&at_limit, "USER.md").map(|f| (f.injected, f.truncated)), Some((10, false)));
    let over = run(&config, &[("USER.md", &x(11))]);
    assert_eq!(account(&over, "USER.md").map(|f| (f.injected, f.truncated)), Some((10, true)));
    let above = Agent { user_max_chars: 90, ..config };
    let general = run(&above, &[("USER.md", &x(60))]);
    assert_eq!(account(&general, "USER.md").map(|f| (f.injected, f.truncated)), Some((50, true)));
}

#[test]
fn the_total_budget_edge() {
    let files = [("IDENTITY.md", x(30)), ("SOUL.md", x(30))];
    let view: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let fits = Agent { bootstrap_max_chars: 40, bootstrap_total_max_chars: 60, ..Agent::default() };
    let snap = run(&fits, &view);
    assert!(snap.files.iter().all(|f| !f.truncated), "{:?}", snap.files);
    let short = Agent { bootstrap_total_max_chars: 59, ..fits };
    let snap = run(&short, &view);
    assert_eq!(account(&snap, "SOUL.md").map(|f| (f.injected, f.truncated)), Some((29, true)));
    assert_eq!(account(&snap, "IDENTITY.md").map(|f| f.truncated), Some(false));
}

#[test]
fn daily_notes_follow_the_day_list_and_skip_missing_days() {
    let config = Agent { daily_memory_days: 1, ..Agent::default() };
    let snap = run(&config, &[("memory/2026-09-07.md", "Today."), ("memory/2026-09-06.md", "Old.")]);
    assert!(snap.text.contains("### 2026-09-07\nToday."));
    assert!(!snap.text.contains("Old."));
    let none = Agent { daily_memory_days: 0, ..Agent::default() };
    assert!(!run(&none, &[("memory/2026-09-07.md", "Today.")]).text.contains("Recent daily memory"));
    let gap = run(&Agent::default(), &[("memory/2026-09-06.md", "Old.")]);
    assert!(gap.text.contains("### 2026-09-06\nOld.") && !gap.text.contains("### 2026-09-07"));
    assert!(account(&gap, "memory/2026-09-07.md").is_none());
}

#[test]
fn wanted_lists_the_files_in_budget_order() {
    let names: Vec<String> = wanted(&Agent::default(), &days()).into_iter().map(|w| w.name).collect();
    let want =
        ["IDENTITY.md", "SOUL.md", "USER.md", "AGENTS.md", "MEMORY.md", "memory/2026-09-07.md", "memory/2026-09-06.md"];
    assert_eq!(names, want);
    let limits: Vec<usize> = wanted(&Agent::default(), &days()).into_iter().map(|w| w.limit).collect();
    assert_eq!(limits, [20_000, 20_000, 4000, 20_000, 20_000, 20_000, 20_000]);
}

#[test]
fn the_fixed_texts_are_always_present() {
    let snap = run(&Agent::default(), &[]);
    for want in [
        "running as Lobstah",
        "Telegram",
        "Only an explicit Lobstah action marks",
        "supersedes any earlier Lobstah context block",
        "## Lobstah",
        "documentation of how Lobstah works",
        "lobstah list",
        "lobstah keep",
        "lobstah done",
        "lobstah doctor",
        "do not restart or stop its",
    ] {
        assert!(snap.text.contains(want), "{want}");
    }
}

#[test]
fn session_facts_are_printed_only_when_known() {
    let session = Session { task_title: "Fix it", task_folder: "/w/t", origin: "telegram", version: "1.2.3" };
    let snap = run_with(&Agent::default(), &[], session);
    for want in ["Task: Fix it", "Task folder: /w/t", "Started from: telegram", "Lobstah 1.2.3"] {
        assert!(snap.text.contains(want), "{want}");
    }
    let bare = run(&Agent::default(), &[]);
    for absent in ["Task: ", "Started from: ", "Task folder: "] {
        assert!(!bare.text.contains(absent), "{absent}");
    }
    assert!(bare.text.contains("conversation.\n\n## Lobstah"));
}

#[test]
fn a_cut_never_splits_a_character() {
    let config = Agent { bootstrap_max_chars: 3, ..Agent::default() };
    let snap = run(&config, &[("SOUL.md", "ééééé")]);
    assert!(snap.text.contains("## Persona\néé\u{e9}\n"));
}
