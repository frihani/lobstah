use super::*;
use crate::testdir::TestDir;

const SECRET: &str = "SECRET-BODY-91c2";

fn input(on: bool) -> Input {
    Input { on, root: "/w".to_owned(), total_max: 60_000, ..Input::default() }
}

fn row(list: &[Check], name: &str) -> (Status, String) {
    let c = list.iter().find(|c| c.name == name).unwrap();
    (c.status, c.detail.clone())
}

fn names(list: &[Check]) -> Vec<&str> {
    list.iter().map(|c| c.name).collect()
}

fn put(root: &Path, name: &str, text: &str) {
    std::fs::write(root.join(name), text).unwrap();
}

#[test]
fn identity_off_gives_one_skip_and_no_isolation_check() {
    let list = checks(&input(false));
    assert_eq!(names(&list), ["agent identity"]);
    assert_eq!(
        row(&list, "agent identity"),
        (Status::Skip, "off; managed sessions get task tracking and no persona".to_owned())
    );
}

#[test]
fn nothing_to_inject_warns_with_the_setup_hint() {
    let list = checks(&input(true));
    assert_eq!(names(&list), ["identity isolation", "agent identity"]);
    assert_eq!(row(&list, "identity isolation").0, Status::Ok);
    assert_eq!(
        row(&list, "agent identity"),
        (Status::Warn, "nothing to inject. Run `lobstah setup` to seed /w".to_owned())
    );
}

#[test]
fn a_truncated_and_a_missing_file_warn_with_names_and_sizes_only() {
    let dir = TestDir::new();
    put(&dir.0, "SOUL.md", &format!("{SECRET} {}", "s".repeat(400)));
    let agent = Agent { bootstrap_max_chars: 100, daily_memory_days: 0, ..Agent::default() };
    let snapshot = snapshot_of(&agent, &dir.0, Some("UTC"));
    let i = Input { snapshot, ..input(true) };
    let list = checks(&i);
    assert_eq!(names(&list), ["identity isolation", "agent identity", "identity budget", "identity files"]);
    let (status, detail) = row(&list, "agent identity");
    assert_eq!(status, Status::Ok);
    assert!(detail.ends_with(" of 60000 characters per session"), "{detail}");
    let (status, detail) = row(&list, "identity budget");
    assert_eq!(status, Status::Warn);
    assert!(detail.starts_with("shortened: SOUL.md (") && detail.contains(" of 4"), "{detail}");
    assert!(detail.ends_with(". Move detail into memory/ or archive/, which are read on demand."));
    let (status, detail) = row(&list, "identity files");
    assert_eq!(status, Status::Warn);
    assert!(detail.starts_with("not present: ") && !detail.contains("SOUL.md"), "{detail}");
    assert!(list.iter().all(|c| !c.detail.contains(SECRET)));
}

#[test]
fn a_full_workspace_has_no_budget_or_files_check() {
    let dir = TestDir::new();
    for n in ["SOUL.md", "IDENTITY.md", "USER.md", "MEMORY.md", "AGENTS.md", "TOOLS.md", "HEARTBEAT.md"] {
        put(&dir.0, n, "short\n");
    }
    let agent = Agent { daily_memory_days: 0, ..Agent::default() };
    let i = Input { snapshot: snapshot_of(&agent, &dir.0, Some("UTC")), ..input(true) };
    let list = checks(&i);
    assert!(!names(&list).contains(&"identity budget"), "{list:?}");
}

#[test]
fn persona_files_in_the_task_folder_warn_with_their_paths() {
    let dir = TestDir::new();
    put(&dir.0, "USER.md", SECRET);
    put(&dir.0, "SOUL.md", SECRET);
    let found = persona_files(Some(&dir.0));
    assert_eq!(found.len(), 2);
    assert!(found[0].ends_with("SOUL.md") && found[1].ends_with("USER.md"));
    let list = checks(&Input { found: found.clone(), ..input(true) });
    let (status, detail) = row(&list, "identity isolation");
    assert_eq!(status, Status::Warn);
    assert!(
        detail.contains(&format!("\n      {}\n      {}\n      Move them under /w.", found[0], found[1])),
        "{detail}"
    );
    assert!(!detail.contains(SECRET));
}

#[test]
fn no_persona_file_is_ok() {
    let dir = TestDir::new();
    assert!(persona_files(Some(&dir.0)).is_empty());
    assert!(persona_files(None).is_empty());
}
