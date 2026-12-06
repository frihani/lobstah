//! Stage 16: the task folder moves on archive, reopen and rename.
//! Every case runs in the sandbox, with the tasks root and an `outside` folder inside it. After each case the harness
//! checks that both are inside the sandbox. Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`:
//! the original moves folders by its own rules, so the stage 16 cases do not apply to it.
//! The adopted-folder rule (no move, no rename) is covered by the unit tests of `lobstah-tasks` and, through the real
//! store and disk, by w19 to w22. Those build an import, so they also skip without `LOBSTAH_ACC_GO_BIN`.
//! The harness adds the `Task:` line to the Go folders, so only the adopted flag can stop a move there.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);
const PROMPT: &str = "Fix the login bug on the acmeco page.";

macro_rules! with_sandbox {
    ($sb:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let _argv_log = $sb.install_fake_claude().unwrap();
        $body
    }};
}

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
}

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

fn view(sb: &Sandbox, id: &str) -> Option<Value> {
    let r = sb.rpc("task.list", &json!({"all": true})).unwrap();
    r["tasks"].as_array()?.iter().find(|t| t["id"] == id).cloned()
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    view(sb, id).and_then(|v| v[k].as_str().map(str::to_owned)).unwrap_or_default()
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

/// A task that has started and got its first prompt, so it has a name and a planned path.
fn named(sb: &Sandbox) -> Task {
    let cwd = sb.root().join("w").join("proj");
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let s = |k: &str| r[k].as_str().ok_or(format!("missing {k}: {r}")).unwrap().to_owned();
    let id = s("task_id");
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let t = Task { id, runtime_id: s("runtime_id"), sid };
    let start =
        json!({"hook_event_name": "SessionStart", "session_id": t.sid, "transcript_path": "", "source": "startup"});
    hook(sb, &t, &start);
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    hook(sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": PROMPT}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
    t
}

fn run(sb: &Sandbox, args: &[&str]) -> (Option<i32>, String) {
    let o = sb.cli(args).unwrap();
    (o.status, format!("{}{}", o.stdout, o.stderr))
}

fn ok(sb: &Sandbox, args: &[&str]) {
    let (status, out) = run(sb, args);
    assert_eq!(status, Some(0), "{args:?}: {out}");
}

fn path_of(sb: &Sandbox, id: &str) -> String {
    let rows: Value = serde_json::from_str(&sb.cli(&["list", "--json", "--all"]).unwrap().stdout).unwrap();
    rows.as_array().unwrap().iter().find(|r| r["id"] == id).unwrap()["task_path"].as_str().unwrap().to_owned()
}

fn md(path: &str) -> String {
    std::fs::read_to_string(Path::new(path).join("task.md")).unwrap()
}

/// Every entry below `dir`: relative path to its kind and bytes, without following a symlink.
fn tree(dir: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, at: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(at).unwrap().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
            let kind = std::fs::symlink_metadata(&p).unwrap().file_type();
            if kind.is_symlink() {
                out.insert(rel, format!("link {}", std::fs::read_link(&p).unwrap().display()));
            } else if kind.is_dir() {
                out.insert(rel, "dir".to_owned());
                walk(base, &p, out);
            } else {
                out.insert(rel, format!("file {}", String::from_utf8_lossy(&std::fs::read(&p).unwrap())));
            }
        }
    }
    let mut out = BTreeMap::new(); // no-mut: filled by the walk
    walk(dir, dir, &mut out);
    out
}

struct Env {
    root: PathBuf,
    outside: PathBuf,
}

/// The tasks root and an outside folder, both inside the sandbox, and a config. `tasks` is the `tasks:` block text.
fn setup(sb: &Sandbox, tasks: &str) -> Env {
    let (root, outside) = (sb.root().join("tasks-root"), sb.root().join("outside"));
    for d in [&root, &outside] {
        sb.assert_inside(d).unwrap();
        std::fs::create_dir(d).unwrap();
    }
    let dir = sb.root().join("c");
    std::fs::create_dir_all(&dir).unwrap();
    let text = format!("workspace:\n  tasks: {}\n  task_directory: '{{slug}}'\n{tasks}", root.display());
    std::fs::write(dir.join("config.yaml"), text).unwrap();
    Env { root, outside }
}

/// A kept task: its folder is in the root.
fn kept(sb: &Sandbox, e: &Env) -> (Task, String) {
    let t = named(sb);
    ok(sb, &["keep", &t.id]);
    let path = path_of(sb, &t.id);
    assert_eq!(Path::new(&path).parent().unwrap(), e.root);
    (t, path)
}

fn year_month(sb: &Sandbox, t: &Task) -> (String, String) {
    let at = field(sb, &t.id, "created_at");
    (at[0..4].to_owned(), at[5..7].to_owned())
}

fn name_of(path: &str) -> String {
    Path::new(path).file_name().unwrap().to_string_lossy().into_owned()
}

fn inside(sb: &Sandbox, e: &Env) {
    sb.assert_inside(&e.root).unwrap();
    sb.assert_inside(&e.outside).unwrap();
}

fn names(dir: &Path) -> Vec<String> {
    tree(dir).keys().filter(|k| !k.contains('/')).cloned().collect()
}

#[test]
fn w01_archive_moves_the_folder_to_the_archive_dir_and_writes_done() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let (before, (yyyy, _)) = (md(&path), year_month(&sb, &t));
        let name = name_of(&path);
        ok(&sb, &["archive", "--force", &t.id]);
        let now = e.root.join("archive").join(&yyyy).join(&name);
        assert_eq!(path_of(&sb, &t.id), now.to_string_lossy());
        assert!(!Path::new(&path).exists());
        let stamp = md(&now.to_string_lossy());
        assert!(stamp.contains("Status: done\nCompleted: "), "{stamp}");
        assert_eq!(
            stamp
                .replacen("Status: done\n", "Status: open\n", 1)
                .lines()
                .filter(|l| !l.starts_with("Completed:"))
                .count(),
            before.lines().count()
        );
        assert_eq!(names(&e.root), ["archive"]);
        assert_eq!(tree(&e.root.join("archive")).len(), 3, "{:?}", tree(&e.root.join("archive")));
        assert!(tree(&e.outside).is_empty());
        inside(&sb, &e);
    });
}

#[test]
fn w02_reopen_moves_the_folder_back_and_sets_open() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let before = md(&path);
        ok(&sb, &["archive", "--force", &t.id]);
        ok(&sb, &["reopen", &t.id]);
        assert_eq!(path_of(&sb, &t.id), path);
        assert_eq!(md(&path), before);
        assert!(!md(&path).contains("Completed:"));
        assert_eq!(names(&e.root), ["archive", &name_of(&path)].map(str::to_owned));
        inside(&sb, &e);
    });
}

#[test]
fn w03_archive_folder_false_moves_nothing() {
    with_sandbox!(sb, {
        let e = setup(&sb, "tasks:\n  archive_folder: false\n");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let before = tree(&e.root);
        ok(&sb, &["archive", "--force", &t.id]);
        assert_eq!(tree(&e.root), before);
        assert_eq!(path_of(&sb, &t.id), path);
        inside(&sb, &e);
    });
}

#[test]
fn w04_a_custom_archive_dir_with_year_and_month_is_used() {
    with_sandbox!(sb, {
        let e = setup(&sb, "tasks:\n  archive_dir: '{tasks}/old/{yyyy}/{mm}'\n");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let (yyyy, mm) = year_month(&sb, &t);
        ok(&sb, &["archive", "--force", &t.id]);
        let now = e.root.join("old").join(yyyy).join(mm).join(name_of(&path));
        assert_eq!(path_of(&sb, &t.id), now.to_string_lossy());
        assert!(md(&now.to_string_lossy()).contains("Status: done"));
        ok(&sb, &["reopen", &t.id]);
        assert_eq!(path_of(&sb, &t.id), path);
        inside(&sb, &e);
    });
}

#[test]
fn w05_an_archive_dir_outside_the_root_moves_nothing() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let text = format!("tasks:\n  archive_dir: '{}/{{yyyy}}'\n", e.outside.display());
        let cfg = sb.root().join("c/config.yaml");
        let mut now = std::fs::read_to_string(&cfg).unwrap(); // no-mut: append the key
        now.push_str(&text);
        std::fs::write(&cfg, now).unwrap();
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let (root_before, md_before) = (tree(&e.root), md(&path));
        ok(&sb, &["archive", "--force", &t.id]);
        assert_eq!((tree(&e.root), md(&path)), (root_before, md_before));
        assert!(tree(&e.outside).is_empty());
        assert_eq!(path_of(&sb, &t.id), path);
        inside(&sb, &e);
    });
}

#[test]
fn w06_a_clash_at_the_target_leaves_both_folders_unchanged() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let (yyyy, _) = year_month(&sb, &t);
        let taken = e.root.join("archive").join(yyyy).join(name_of(&path));
        std::fs::create_dir_all(&taken).unwrap();
        std::fs::write(taken.join("mine.txt"), "other\n").unwrap();
        let before = tree(&e.root);
        ok(&sb, &["archive", "--force", &t.id]);
        assert_eq!(tree(&e.root), before);
        assert!(tree(&e.outside).is_empty());
        assert_eq!(path_of(&sb, &t.id), path);
        inside(&sb, &e);
    });
}

#[test]
fn w07_a_folder_whose_task_md_names_another_task_is_not_moved() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let other = md(&path).replace("Task: ", "Task: zz");
        std::fs::write(Path::new(&path).join("task.md"), &other).unwrap();
        let before = tree(&e.root);
        ok(&sb, &["archive", "--force", &t.id]);
        assert_eq!(tree(&e.root), before);
        assert!(tree(&e.outside).is_empty());
        assert_eq!(path_of(&sb, &t.id), path);
        inside(&sb, &e);
    });
}

#[test]
fn w08_a_folder_replaced_by_a_symlink_is_not_moved() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let real = e.outside.join("real");
        std::fs::rename(&path, &real).unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        let (root_before, out_before) = (tree(&e.root), tree(&e.outside));
        ok(&sb, &["archive", "--force", &t.id]);
        assert_eq!((tree(&e.root), tree(&e.outside)), (root_before, out_before));
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert!(!e.root.join("archive").exists());
        inside(&sb, &e);
    });
}

#[test]
fn w09_an_archive_dir_part_that_is_a_symlink_outside_moves_nothing() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        std::os::unix::fs::symlink(&e.outside, e.root.join("archive")).unwrap();
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let (root_before, md_before) = (tree(&e.root), md(&path));
        ok(&sb, &["archive", "--force", &t.id]);
        assert_eq!((tree(&e.root), md(&path)), (root_before, md_before));
        assert!(tree(&e.outside).is_empty(), "{:?}", tree(&e.outside));
        inside(&sb, &e);
    });
}

#[test]
fn w10_a_task_with_no_folder_archives_and_creates_nothing() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb);
        ok(&sb, &["archive", "--force", &t.id]);
        assert!(tree(&e.root).is_empty() && tree(&e.outside).is_empty());
        assert_eq!(field(&sb, &t.id, "lifecycle"), "ARCHIVED");
        ok(&sb, &["reopen", &t.id]);
        assert!(tree(&e.root).is_empty());
        inside(&sb, &e);
    });
}

#[test]
fn w11_a_living_folder_is_not_moved() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        std::fs::write(Path::new(&path).join("task.md"), md(&path).replace("Status: open", "Status: living")).unwrap();
        let before = tree(&e.root);
        ok(&sb, &["archive", "--force", &t.id]);
        assert_eq!(tree(&e.root), before);
        assert!(tree(&e.outside).is_empty());
        assert_eq!(path_of(&sb, &t.id), path);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "ARCHIVED");
        inside(&sb, &e);
    });
}

#[test]
fn w12_renaming_a_done_task_renames_the_folder_and_the_title_line() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        ok(&sb, &["done", "--force", &t.id]);
        let before = md(&path);
        ok(&sb, &["rename", &t.id, "Chosen name here"]);
        let now = e.root.join("chosen-name-here");
        assert_eq!(path_of(&sb, &t.id), now.to_string_lossy());
        assert!(!Path::new(&path).exists());
        let first = md(&now.to_string_lossy());
        assert!(first.starts_with("# Chosen name here\n"), "{first}");
        assert_eq!(first.lines().skip(1).collect::<Vec<_>>(), before.lines().skip(1).collect::<Vec<_>>());
        assert_eq!(names(&e.root), ["chosen-name-here"]);
        inside(&sb, &e);
    });
}

#[test]
fn w13_renaming_an_open_task_keeps_the_folder_name() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        let before = tree(&e.root);
        ok(&sb, &["rename", &t.id, "Chosen name here"]);
        assert_eq!(tree(&e.root), before);
        assert_eq!(path_of(&sb, &t.id), path);
        assert_eq!(field(&sb, &t.id, "title"), "Chosen name here");
        inside(&sb, &e);
    });
}

#[test]
fn w14_rename_folder_false_renames_nothing() {
    with_sandbox!(sb, {
        let e = setup(&sb, "tasks:\n  rename_folder: false\n");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        ok(&sb, &["done", "--force", &t.id]);
        let before = tree(&e.root);
        ok(&sb, &["rename", &t.id, "Chosen name here"]);
        assert_eq!(tree(&e.root), before);
        assert_eq!(path_of(&sb, &t.id), path);
        inside(&sb, &e);
    });
}

#[test]
fn w15_a_rename_clash_leaves_both_folders_unchanged() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        ok(&sb, &["done", "--force", &t.id]);
        let taken = e.root.join("chosen-name-here");
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(taken.join("mine.txt"), "other\n").unwrap();
        let before = tree(&e.root);
        ok(&sb, &["rename", &t.id, "Chosen name here"]);
        assert_eq!(tree(&e.root), before);
        assert_eq!(path_of(&sb, &t.id), path);
        inside(&sb, &e);
    });
}

#[test]
fn w16_a_reopen_clash_leaves_the_archived_folder_in_place() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, path) = kept(&sb, &e);
        ok(&sb, &["archive", "--force", &t.id]);
        let archived = path_of(&sb, &t.id);
        std::fs::create_dir(&path).unwrap();
        std::fs::write(Path::new(&path).join("mine.txt"), "other\n").unwrap();
        let before = tree(&e.root);
        ok(&sb, &["reopen", &t.id]);
        assert_eq!(tree(&e.root), before);
        assert_eq!(path_of(&sb, &t.id), archived);
        assert_eq!(field(&sb, &t.id, "lifecycle"), "OPEN");
        let (status, out) = run(&sb, &["keep", &t.id]);
        assert_eq!(status, Some(1), "{out}");
        assert_eq!((tree(&e.root), path_of(&sb, &t.id)), (before, archived));
        inside(&sb, &e);
    });
}

#[test]
fn w17_renaming_an_archived_task_renames_the_folder_in_the_archive_dir() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, _) = kept(&sb, &e);
        let (yyyy, _) = year_month(&sb, &t);
        ok(&sb, &["archive", "--force", &t.id]);
        ok(&sb, &["rename", &t.id, "Chosen name here"]);
        let now = e.root.join("archive").join(yyyy).join("chosen-name-here");
        assert_eq!(path_of(&sb, &t.id), now.to_string_lossy());
        assert!(md(&now.to_string_lossy()).starts_with("# Chosen name here\n"));
        assert_eq!(names(&e.root), ["archive"]);
        inside(&sb, &e);
    });
}

#[test]
fn w18_keep_on_an_archived_task_with_an_archived_folder_is_refused() {
    with_sandbox!(sb, {
        let e = setup(&sb, "");
        let _d = common::started(&sb);
        let (t, _) = kept(&sb, &e);
        ok(&sb, &["archive", "--force", &t.id]);
        let (before, at) = (tree(&e.root), path_of(&sb, &t.id));
        let (status, out) = run(&sb, &["keep", &t.id]);
        assert_eq!(status, Some(1), "{out}");
        assert_eq!((tree(&e.root), path_of(&sb, &t.id)), (before, at));
        inside(&sb, &e);
    });
}
