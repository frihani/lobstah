//! Stage 19: `lobstah delete` and `task.delete` (SPEC 31.1). The task folder is never removed in this slice.
//! Delete removes the database rows and ends the session. Every case checks that a folder stays byte for byte.
//! Every case runs in the sandbox. The cases skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the original
//! deletes the folder too and words its report in other ways, so these cases do not apply to it. The adopted case also
//! needs `LOBSTAH_ACC_GO_BIN`. `run` is not run after a delete: the harness never runs it, so `task.attach`,
//! `task.complete`, `task.esc` and `task.stop` stand for the commands that name a missing task.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::Sandbox;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);
const PROMPT: &str = "Fix the login bug on the acmeco page.";

macro_rules! with_sandbox {
    ($sb:ident, $e:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let _argv_log = $sb.install_fake_claude().unwrap();
        let $e = setup(&$sb);
        let _ = &$e;
        let _d = common::started(&$sb);
        $body
    }};
}

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
    session: String,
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

fn tasks(sb: &Sandbox) -> Vec<Value> {
    sb.rpc("task.list", &json!({"all": true})).unwrap()["tasks"].as_array().unwrap().clone()
}

fn view(sb: &Sandbox, id: &str) -> Option<Value> {
    tasks(sb).into_iter().find(|t| t["id"] == id)
}

fn field(sb: &Sandbox, id: &str, k: &str) -> String {
    view(sb, id).and_then(|v| v[k].as_str().map(str::to_owned)).unwrap_or_default()
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

fn setup(sb: &Sandbox) -> PathBuf {
    let root = sb.root().join("tasks-root");
    sb.assert_inside(&root).unwrap();
    std::fs::create_dir(&root).unwrap();
    let dir = sb.root().join("c");
    std::fs::create_dir_all(&dir).unwrap();
    let text = format!("workspace:\n  tasks: {}\n  task_directory: '{{slug}}'\n", root.display());
    std::fs::write(dir.join("config.yaml"), text).unwrap();
    root
}

/// A task with a live session. `prompted` also sends the first prompt, which makes the turn WORKING.
fn create(sb: &Sandbox, cwd_name: &str, prompted: bool) -> Task {
    let cwd = sb.root().join("w").join(cwd_name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let t = Task {
        id,
        runtime_id: r["runtime_id"].as_str().unwrap().to_owned(),
        sid,
        session: r["tmux_session"].as_str().unwrap().to_owned(),
    };
    let start =
        json!({"hook_event_name": "SessionStart", "session_id": t.sid, "transcript_path": "", "source": "startup"});
    hook(sb, &t, &start);
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    if prompted {
        hook(sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": PROMPT}));
        poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
    }
    t
}

/// A kept, idle task: its folder is in the root.
fn kept_idle(sb: &Sandbox, name: &str) -> (Task, String) {
    let t = create(sb, name, true);
    hook(sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid}));
    poll("the turn to end", || (field(sb, &t.id, "turn") != "WORKING").then_some(()));
    assert_eq!(sb.cli(&["keep", &t.id]).unwrap().status, Some(0));
    let path = field(sb, &t.id, "task_path");
    assert!(Path::new(&path).join("task.md").is_file(), "{path}");
    (t, path)
}

fn alive(sb: &Sandbox, t: &Task) -> bool {
    sb.tmux(&["has-session", "-t", &t.session]).unwrap().status == Some(0)
}

fn sessions(sb: &Sandbox) -> String {
    sb.tmux(&["list-sessions"]).unwrap().stdout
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

/// What a no-op must keep: the task list, the session list and the whole tasks root.
fn snapshot(sb: &Sandbox, root: &Path) -> (Vec<Value>, String, BTreeMap<String, String>) {
    (tasks(sb), sessions(sb), tree(root))
}

fn cli(sb: &Sandbox, args: &[&str]) -> (Option<i32>, String, String) {
    let o = sb.cli(args).unwrap();
    (o.status, o.stdout, o.stderr)
}

/// The whole text of the sandbox database, read with the `sqlite3` tool in read-only mode.
fn db_dump(sb: &Sandbox) -> String {
    let db = sb.root().join("s").join("state.db");
    sb.assert_inside(&db).unwrap();
    let o = std::process::Command::new("sqlite3").args(["-readonly"]).arg(&db).arg(".dump").output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The text of every daemon log file of the sandbox.
fn daemon_logs(sb: &Sandbox) -> String {
    let mut all = String::new(); // no-mut: the text grows
    for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with("daemon") {
            all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    all
}

fn gone(sb: &Sandbox, t: &Task) {
    assert!(view(sb, &t.id).is_none(), "still listed");
    assert!(!alive(sb, t), "session alive");
    assert!(!db_dump(sb).contains(&t.id), "a row names the task");
}

#[test]
fn z01_the_first_call_changes_nothing() {
    with_sandbox!(sb, root, {
        let (t, path) = kept_idle(&sb, "proj");
        let before = snapshot(&sb, &root);
        let dump = db_dump(&sb);
        let r = sb.rpc("task.delete", &json!({"selector": t.id})).unwrap();
        assert_eq!((&r["needs_confirmation"], &r["task_id"]), (&json!(true), &json!(t.id)));
        assert_eq!((&r["folder_exists"], &r["task_path"]), (&json!(true), &json!(path)));
        assert_eq!(r["live"], true);
        let r = sb.rpc("task.delete", &json!({"selector": t.id, "confirm": false})).unwrap();
        assert_eq!(r["needs_confirmation"], true);
        assert_eq!(snapshot(&sb, &root), before);
        assert_eq!(db_dump(&sb), dump);
        assert!(alive(&sb, &t));
    });
}

#[test]
fn z02_no_terminal_and_no_yes_exits_2_reads_nothing_and_changes_nothing() {
    with_sandbox!(sb, root, {
        let (t, _) = kept_idle(&sb, "proj");
        let before = snapshot(&sb, &root);
        let title = field(&sb, &t.id, "title");
        let o = sb.cli_stdin(&["delete", &t.id], "y\n").unwrap();
        assert_eq!(o.status, Some(2), "{}{}", o.stdout, o.stderr);
        assert!(o.stderr.contains("--yes"), "{}", o.stderr);
        assert!(o.stdout.starts_with(&format!("Delete \"{title}\"?")), "{}", o.stdout);
        assert!(o.stdout.contains("This cannot be undone."), "{}", o.stdout);
        assert!(!o.stdout.contains("Deleted"), "{}", o.stdout);
        assert_eq!(snapshot(&sb, &root), before);
        assert!(alive(&sb, &t));
    });
}

#[test]
fn z03_yes_deletes_an_idle_live_task_and_keeps_the_folder() {
    with_sandbox!(sb, root, {
        let (t, path) = kept_idle(&sb, "proj");
        assert!(alive(&sb, &t));
        let folder = tree(Path::new(&path));
        let (status, out, err) = cli(&sb, &["delete", "--yes", &t.id]);
        assert_eq!(status, Some(0), "{out}{err}");
        assert!(out.contains("Deleted "), "{out}");
        assert!(out.contains(&format!("The folder was kept: {path}")), "{out}");
        gone(&sb, &t);
        assert_eq!(tree(Path::new(&path)), folder);
        assert!(Path::new(&path).join("task.md").is_file());
        assert!(!cli(&sb, &["list", "--all"]).1.contains(&t.id[..8]));
    });
}

#[test]
fn z04_a_working_task_is_reported_as_working_and_yes_deletes_it() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "proj", true);
        let before = snapshot(&sb, &root);
        let (status, out, _) = cli(&sb, &["delete", &t.id]);
        assert_eq!(status, Some(2));
        assert!(out.contains("  Claude is working in this task now."), "{out}");
        assert!(out.contains("A live Claude session exists"), "{out}");
        assert_eq!(snapshot(&sb, &root), before);
        assert!(alive(&sb, &t));
        let (status, out, err) = cli(&sb, &["delete", "--yes", &t.id]);
        assert_eq!(status, Some(0), "{out}{err}");
        gone(&sb, &t);
    });
}

#[test]
fn z05_a_done_task_is_deleted_and_its_folder_stays() {
    with_sandbox!(sb, root, {
        let (t, path) = kept_idle(&sb, "proj");
        assert_eq!(cli(&sb, &["done", &t.id]).0, Some(0));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
        let folder = tree(&root);
        let (status, out, err) = cli(&sb, &["delete", "--yes", &t.id]);
        assert_eq!(status, Some(0), "{out}{err}");
        gone(&sb, &t);
        assert_eq!(tree(&root), folder);
        assert!(Path::new(&path).is_dir());
    });
}

#[test]
fn z06_an_archived_task_is_deleted_and_its_archive_folder_stays() {
    with_sandbox!(sb, root, {
        let (t, _) = kept_idle(&sb, "proj");
        assert_eq!(cli(&sb, &["archive", "--force", &t.id]).0, Some(0));
        let path = field(&sb, &t.id, "task_path");
        assert!(path.contains("/archive/") && Path::new(&path).is_dir(), "{path}");
        let folder = tree(&root);
        let (status, out, err) = cli(&sb, &["delete", "--yes", &t.id]);
        assert_eq!(status, Some(0), "{out}{err}");
        assert!(out.contains(&format!("The folder was kept: {path}")), "{out}");
        gone(&sb, &t);
        assert_eq!(tree(&root), folder);
    });
}

#[test]
fn z07_a_task_with_no_folder_is_deleted_and_nothing_is_created() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "proj", false);
        let (status, out, _) = cli(&sb, &["delete", &t.id]);
        assert_eq!(status, Some(2));
        assert!(out.contains("no folder was ever created"), "{out}");
        let (status, out, err) = cli(&sb, &["delete", "--yes", &t.id]);
        assert_eq!(status, Some(0), "{out}{err}");
        assert!(out.contains("No folder was ever created."), "{out}");
        gone(&sb, &t);
        assert!(tree(&root).is_empty());
    });
}

#[test]
fn z08_a_paused_task_that_needs_recovery_is_deleted() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "proj", true);
        assert_eq!(sb.tmux(&["kill-session", "-t", &t.session]).unwrap().status, Some(0));
        sb.rpc("task.sync", &json!({})).unwrap();
        assert_eq!(field(&sb, &t.id, "recovery"), "INTERRUPTED_WORK");
        let (status, out, err) = cli(&sb, &["delete", "--yes", &t.id]);
        assert_eq!(status, Some(0), "{out}{err}");
        gone(&sb, &t);
        assert!(tree(&root).is_empty());
    });
}

#[test]
fn z10_an_unknown_selector_fails_and_changes_nothing() {
    with_sandbox!(sb, root, {
        let (t, _) = kept_idle(&sb, "proj");
        let before = snapshot(&sb, &root);
        let (status, out, err) = cli(&sb, &["delete", "--yes", "zzz-no-such-task"]);
        assert_eq!(status, Some(1), "{out}{err}");
        assert!(err.contains("no task matches"), "{err}");
        assert_eq!(snapshot(&sb, &root), before);
        assert!(alive(&sb, &t));
    });
}

#[test]
fn z11_yes_with_no_task_refuses_and_deletes_nothing() {
    with_sandbox!(sb, root, {
        let (t, _) = kept_idle(&sb, "proj");
        let before = snapshot(&sb, &root);
        for args in [&["delete", "--yes"][..], &["delete"]] {
            let (status, out, err) = cli(&sb, args);
            assert_eq!(status, Some(2), "{args:?}: {out}{err}");
            assert!(out.is_empty(), "{out}");
        }
        assert_eq!(snapshot(&sb, &root), before);
        assert!(alive(&sb, &t));
    });
}

#[test]
fn z12_the_session_and_rows_of_another_task_are_untouched() {
    with_sandbox!(sb, root, {
        let (a, a_path) = kept_idle(&sb, "alpha");
        let (b, b_path) = kept_idle(&sb, "bravo");
        let other = view(&sb, &b.id).unwrap();
        let other_folder = tree(Path::new(&b_path));
        assert_eq!(cli(&sb, &["delete", "--yes", &a.id]).0, Some(0));
        gone(&sb, &a);
        assert!(alive(&sb, &b));
        assert_eq!(view(&sb, &b.id).unwrap(), other);
        assert_eq!(tree(Path::new(&b_path)), other_folder);
        assert!(db_dump(&sb).contains(&b.id));
        assert!(Path::new(&a_path).is_dir());
    });
}

#[test]
fn z13_the_daemon_log_has_no_title() {
    with_sandbox!(sb, root, {
        let (t, _) = kept_idle(&sb, "proj");
        let title = "Zebra-secret-title-4711";
        assert_eq!(cli(&sb, &["rename", &t.id, title]).0, Some(0));
        let (status, out, _) = cli(&sb, &["delete", &t.id]);
        assert_eq!(status, Some(2));
        assert!(out.contains(title), "{out}");
        assert_eq!(cli(&sb, &["delete", "--yes", &t.id]).0, Some(0));
        gone(&sb, &t);
        assert!(!daemon_logs(&sb).contains(title), "the daemon log names the title");
        assert!(!tree(&root).is_empty());
    });
}

#[test]
fn z14_a_second_delete_of_the_same_id_is_not_found() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "proj", false);
        assert_eq!(cli(&sb, &["delete", "--yes", &t.id]).0, Some(0));
        let (status, out, err) = cli(&sb, &["delete", "--yes", &t.id]);
        assert_eq!(status, Some(1), "{out}{err}");
        assert!(err.contains("no task matches"), "{err}");
        let e = sb.rpc("task.delete", &json!({"selector": t.id, "confirm": true})).unwrap_err();
        assert_eq!(e.code, "TASK_NOT_FOUND");
        assert!(tree(&root).is_empty());
    });
}

#[test]
fn z15_the_database_holds_no_row_of_the_task_in_any_table() {
    with_sandbox!(sb, root, {
        let (t, _) = kept_idle(&sb, "proj");
        let (b, _) = kept_idle(&sb, "other");
        hook(&sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": PROMPT}));
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": "done"}));
        let dump = db_dump(&sb);
        assert!(dump.contains(&t.id) && dump.contains(&b.id));
        assert_eq!(cli(&sb, &["delete", "--yes", &t.id]).0, Some(0));
        let after = db_dump(&sb);
        assert!(!after.contains(&t.id) && !after.contains(&t.sid), "a row names the deleted task");
        assert!(after.contains(&b.id) && after.contains(&b.sid));
        assert!(!tree(&root).is_empty());
    });
}

#[test]
fn z16_a_confirmed_call_needs_the_full_id_and_a_short_ambiguous_selector_deletes_nothing() {
    with_sandbox!(sb, root, {
        let a = create(&sb, "twin", false);
        let b = create(&sb, "twin", false);
        let before = snapshot(&sb, &root);
        let e = sb.rpc("task.delete", &json!({"selector": "twi", "confirm": true})).unwrap_err();
        assert_eq!(e.code, "INVALID_REQUEST", "{e:?}");
        assert!(e.message.contains("full task id"), "{e:?}");
        assert_eq!(snapshot(&sb, &root), before);
        assert!(alive(&sb, &a) && alive(&sb, &b));
        sb.rpc("task.delete", &json!({"selector": a.id, "confirm": true})).unwrap();
        assert!(!alive(&sb, &a) && alive(&sb, &b));
    });
}

#[test]
fn z17_a_deleted_task_gives_not_found_to_every_command() {
    with_sandbox!(sb, root, {
        let (t, _) = kept_idle(&sb, "proj");
        assert_eq!(cli(&sb, &["delete", "--yes", &t.id]).0, Some(0));
        for method in ["task.attach", "task.complete", "task.esc", "task.stop", "task.get", "task.delete"] {
            let e = sb.rpc(method, &json!({"selector": t.id, "confirm": true})).unwrap_err();
            assert_eq!(e.code, "TASK_NOT_FOUND", "{method}");
        }
        for verb in ["done", "stop", "esc", "archive", "reopen"] {
            let (status, out, err) = cli(&sb, &[verb, &t.id]);
            assert_eq!(status, Some(1), "{verb}: {out}{err}");
            assert!(err.contains("no task matches"), "{verb}: {err}");
        }
        assert!(!tree(&root).is_empty());
    });
}

#[test]
fn z18_a_new_task_can_be_created_after_a_delete() {
    with_sandbox!(sb, root, {
        let (t, _) = kept_idle(&sb, "proj");
        assert_eq!(cli(&sb, &["delete", "--yes", &t.id]).0, Some(0));
        let n = create(&sb, "proj", false);
        assert_ne!(n.id, t.id);
        let all = tasks(&sb);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0]["id"], n.id);
        assert!(alive(&sb, &n));
        assert!(!tree(&root).is_empty());
    });
}

#[test]
fn z19_json_prints_the_report_and_the_result() {
    with_sandbox!(sb, root, {
        let (t, path) = kept_idle(&sb, "proj");
        let (status, out, _) = cli(&sb, &["delete", "--json", &t.id]);
        assert_eq!(status, Some(2));
        let report: Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!((&report["needs_confirmation"], &report["task_path"]), (&json!(true), &json!(path)));
        let (status, out, _) = cli(&sb, &["delete", "--json", "--yes", &t.id]);
        assert_eq!(status, Some(0));
        let done: Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(
            (&done["deleted"], &done["folder_kept"], &done["task_id"]),
            (&json!(true), &json!(true), &json!(t.id))
        );
        gone(&sb, &t);
    });
}
