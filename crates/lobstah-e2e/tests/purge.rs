//! Stage 20: `lobstah purge` and `task.purge` (SPEC 31.2, first half: empty initiated tasks).
//! An eligible task has turn NEW and is DONE or ARCHIVED. Purge never touches a task folder or any file.
//! Every case runs in the sandbox. The cases skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the
//! original also handles Telegram topics and removes folders, so these cases do not apply to it.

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

struct World {
    open_new: Task,
    done_new: Task,
    archived_new: Task,
    done_prompted: Task,
    kept: Task,
    kept_path: String,
}

fn idle(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid}));
    poll("the turn to end", || (field(sb, &t.id, "turn") != "WORKING").then_some(()));
}

fn finish(sb: &Sandbox, verb: &str, t: &Task) {
    let (status, out, err) = cli(sb, &[verb, &t.id]);
    assert_eq!(status, Some(0), "{out}{err}");
}

fn world(sb: &Sandbox) -> World {
    let done_new = create(sb, "dn", false);
    finish(sb, "done", &done_new);
    let archived_new = create(sb, "an", false);
    finish(sb, "archive", &archived_new);
    let open_new = create(sb, "on", false);
    let done_prompted = create(sb, "dp", true);
    idle(sb, &done_prompted);
    finish(sb, "done", &done_prompted);
    let (kept, kept_path) = kept_idle(sb, "kp");
    finish(sb, "done", &kept);
    World { open_new, done_new, archived_new, done_prompted, kept, kept_path }
}

fn purge_ids(sb: &Sandbox) -> Vec<String> {
    let r = sb.rpc("task.purge", &json!({"confirm": false})).unwrap();
    assert_eq!(r["needs_confirmation"], true);
    // no-mut: sorted below
    let mut ids: Vec<String> =
        r["candidates"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_owned()).collect();
    ids.sort();
    ids
}

fn sorted(ids: &[&Task]) -> Vec<String> {
    // no-mut: sorted below
    let mut v: Vec<String> = ids.iter().map(|t| t.id.clone()).collect();
    v.sort();
    v
}

#[test]
fn p01_the_first_call_lists_exactly_the_eligible_tasks_and_changes_nothing() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let before = snapshot(&sb, &root);
        let dump = db_dump(&sb);
        assert_eq!(purge_ids(&sb), sorted(&[&w.done_new, &w.archived_new]));
        let r = sb.rpc("task.purge", &json!({"confirm": false, "ids": [w.done_new.id]})).unwrap();
        assert_eq!(r["candidates"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot(&sb, &root), before);
        assert_eq!(db_dump(&sb), dump);
        assert!(alive(&sb, &w.open_new));
    });
}

#[test]
fn p02_no_terminal_and_no_yes_exits_2_reads_nothing_and_changes_nothing() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let before = snapshot(&sb, &root);
        let dump = db_dump(&sb);
        let title = field(&sb, &w.done_new.id, "title");
        let o = sb.cli_stdin(&["purge"], "y\n").unwrap();
        assert_eq!(o.status, Some(2), "{}{}", o.stdout, o.stderr);
        assert!(o.stderr.contains("--yes"), "{}", o.stderr);
        assert!(o.stdout.starts_with("2 initiated session(s) with no output, eligible for deletion:"), "{}", o.stdout);
        assert!(o.stdout.contains(&title) && o.stdout.contains(", started "), "{}", o.stdout);
        assert!(o.stdout.contains("not handled in this version"), "{}", o.stdout);
        assert!(!o.stdout.contains("Purged"), "{}", o.stdout);
        assert_eq!(snapshot(&sb, &root), before);
        assert_eq!(db_dump(&sb), dump);
    });
}

#[test]
fn p03_yes_deletes_exactly_the_eligible_tasks() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let keep: Vec<Value> =
            [&w.open_new, &w.done_prompted, &w.kept].iter().map(|t| view(&sb, &t.id).unwrap()).collect();
        let (status, out, err) = cli(&sb, &["purge", "--yes"]);
        assert_eq!(status, Some(0), "{out}{err}");
        assert!(out.contains("Purged: 2 deleted, 0 skipped, 0 failed."), "{out}");
        gone(&sb, &w.done_new);
        gone(&sb, &w.archived_new);
        let now: Vec<Value> =
            [&w.open_new, &w.done_prompted, &w.kept].iter().map(|t| view(&sb, &t.id).unwrap()).collect();
        assert_eq!(now, keep);
        assert!(!cli(&sb, &["list", "--all"]).1.contains(&w.done_new.id[..8]));
    });
}

#[test]
fn p04_an_open_new_task_is_never_touched() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "on", false);
        assert_eq!(field(&sb, &t.id, "turn"), "NEW");
        let before = snapshot(&sb, &root);
        assert!(purge_ids(&sb).is_empty());
        let r = sb.rpc("task.purge", &json!({"confirm": true, "ids": [t.id]})).unwrap();
        assert_eq!((r["deleted"].as_array().unwrap().len(), r["skipped"].as_array().unwrap().len()), (0, 1));
        assert_eq!(snapshot(&sb, &root), before);
        assert!(alive(&sb, &t));
    });
}

#[test]
fn p05_a_done_task_that_had_a_prompt_stays() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "dp", true);
        idle(&sb, &t);
        finish(&sb, "done", &t);
        let before = view(&sb, &t.id).unwrap();
        assert!(purge_ids(&sb).is_empty());
        let (status, out, _) = cli(&sb, &["purge", "--yes"]);
        assert_eq!(status, Some(0));
        assert_eq!(out.trim(), "No empty initiated tasks to purge.");
        assert_eq!(view(&sb, &t.id).unwrap(), before);
        assert!(db_dump(&sb).contains(&t.id));
    });
}

#[test]
fn p06_an_archived_new_task_goes() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "an", false);
        finish(&sb, "archive", &t);
        assert_eq!(purge_ids(&sb), std::slice::from_ref(&t.id));
        assert_eq!(cli(&sb, &["purge", "--yes"]).0, Some(0));
        gone(&sb, &t);
    });
}

#[test]
fn p07_a_new_task_with_a_kept_folder_is_not_eligible_and_its_folder_is_equal() {
    with_sandbox!(sb, root, {
        let t = create(&sb, "kn", false);
        assert_eq!(sb.cli(&["keep", &t.id]).unwrap().status, Some(0));
        let path = field(&sb, &t.id, "task_path");
        assert!(Path::new(&path).join("task.md").is_file(), "{path}");
        assert_eq!(field(&sb, &t.id, "turn"), "NEW");
        finish(&sb, "done", &t);
        let folder = tree(Path::new(&path));
        assert!(purge_ids(&sb).is_empty());
        assert_eq!(cli(&sb, &["purge", "--yes"]).0, Some(0));
        let r = sb.rpc("task.purge", &json!({"confirm": true, "ids": [t.id]})).unwrap();
        assert_eq!(r["deleted"].as_array().unwrap().len(), 0);
        assert_eq!(r["skipped"], json!([t.id]));
        assert_eq!(tree(Path::new(&path)), folder);
        assert!(view(&sb, &t.id).is_some());
    });
}

#[test]
fn p08_the_whole_tasks_root_tree_is_equal_after_a_purge() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let before = tree(&root);
        assert!(!before.is_empty());
        assert_eq!(cli(&sb, &["purge", "--yes"]).0, Some(0));
        gone(&sb, &w.done_new);
        assert_eq!(tree(&root), before);
        assert!(Path::new(&w.kept_path).join("task.md").is_file());
    });
}

#[test]
fn p09_the_session_of_another_task_stays_alive() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let other = view(&sb, &w.open_new.id).unwrap();
        assert_eq!(cli(&sb, &["purge", "--yes"]).0, Some(0));
        assert!(alive(&sb, &w.open_new));
        assert_eq!(view(&sb, &w.open_new.id).unwrap(), other);
        assert!(sessions(&sb).contains(&w.open_new.session));
    });
}

#[test]
fn p10_a_confirmed_call_with_a_not_eligible_id_deletes_nothing_and_reports_it_skipped() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let before = snapshot(&sb, &root);
        let dump = db_dump(&sb);
        let ids = [&w.open_new.id, &w.done_prompted.id, &w.kept.id];
        let r = sb.rpc("task.purge", &json!({"confirm": true, "ids": ids})).unwrap();
        assert_eq!(r["deleted"], json!([]));
        assert_eq!(r["failed"], json!([]));
        assert_eq!(r["skipped"], json!(ids));
        assert_eq!(snapshot(&sb, &root), before);
        assert_eq!(db_dump(&sb), dump);
    });
}

#[test]
fn p11_a_short_id_or_a_title_deletes_nothing() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let before = snapshot(&sb, &root);
        let title = field(&sb, &w.done_new.id, "title");
        let asked = [w.done_new.id[..8].to_owned(), title, w.archived_new.id.to_uppercase(), String::new()];
        let r = sb.rpc("task.purge", &json!({"confirm": true, "ids": asked})).unwrap();
        assert_eq!(r["deleted"], json!([]));
        assert_eq!(r["skipped"].as_array().unwrap().len(), 4);
        assert_eq!(snapshot(&sb, &root), before);
        assert_eq!(purge_ids(&sb), sorted(&[&w.done_new, &w.archived_new]));
    });
}

#[test]
fn p12_a_task_reopened_between_the_two_calls_is_skipped() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let ids = purge_ids(&sb);
        assert_eq!(ids.len(), 2);
        finish(&sb, "reopen", &w.done_new);
        let r = sb.rpc("task.purge", &json!({"confirm": true, "ids": ids})).unwrap();
        let deleted: Vec<&str> =
            r["deleted"].as_array().unwrap().iter().map(|t| t["task_id"].as_str().unwrap()).collect();
        assert_eq!(deleted, [w.archived_new.id.as_str()]);
        assert_eq!(r["skipped"], json!([w.done_new.id]));
        assert!(view(&sb, &w.done_new.id).is_some());
        gone(&sb, &w.archived_new);
    });
}

#[test]
fn p13_no_candidates_prints_one_line_and_exits_0() {
    with_sandbox!(sb, root, {
        let _open = create(&sb, "on", false);
        for args in [&["purge"][..], &["purge", "--yes"][..]] {
            let o = sb.cli_stdin(args, "").unwrap();
            assert_eq!(o.status, Some(0), "{}{}", o.stdout, o.stderr);
            assert_eq!(o.stdout, "No empty initiated tasks to purge.\n");
        }
    });
}

#[test]
fn p14_an_empty_id_list_deletes_nothing() {
    with_sandbox!(sb, root, {
        let _w = world(&sb);
        let before = snapshot(&sb, &root);
        let r = sb.rpc("task.purge", &json!({"confirm": true, "ids": []})).unwrap();
        assert_eq!(
            (r["deleted"].clone(), r["skipped"].clone(), r["failed"].clone()),
            (json!([]), json!([]), json!([]))
        );
        let r = sb.rpc("task.purge", &json!({"confirm": true})).unwrap();
        assert_eq!(r["deleted"], json!([]));
        assert_eq!(snapshot(&sb, &root), before);
    });
}

#[test]
fn p15_json_prints_the_candidates_and_the_result() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let (status, out, _) = cli(&sb, &["purge", "--json"]);
        assert_eq!(status, Some(2));
        let first: Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(first["needs_confirmation"], true);
        assert_eq!(first["candidates"].as_array().unwrap().len(), 2);
        let (status, out, _) = cli(&sb, &["purge", "--json", "--yes"]);
        assert_eq!(status, Some(0));
        let last: Value = serde_json::from_str(out.trim().lines().last().unwrap()).unwrap();
        assert_eq!(
            (last["deleted"].as_array().unwrap().len(), &last["skipped"], &last["failed"]),
            (2, &json!([]), &json!([]))
        );
        gone(&sb, &w.done_new);
        let (status, out, _) = cli(&sb, &["purge", "--json"]);
        assert_eq!(status, Some(0));
        assert_eq!(serde_json::from_str::<Value>(out.trim()).unwrap()["candidates"], json!([]));
    });
}

#[test]
fn p16_the_daemon_log_has_no_title() {
    with_sandbox!(sb, root, {
        let w = world(&sb);
        let title = "Zebra-secret-title-4711";
        assert_eq!(cli(&sb, &["rename", &w.done_new.id, title]).0, Some(0));
        let (status, out, _) = cli(&sb, &["purge"]);
        assert_eq!(status, Some(2));
        assert!(out.contains(title), "{out}");
        assert_eq!(cli(&sb, &["purge", "--yes"]).0, Some(0));
        gone(&sb, &w.done_new);
        assert!(!daemon_logs(&sb).contains(title), "the daemon log names the title");
    });
}

#[test]
fn p17_a_second_purge_finds_nothing() {
    with_sandbox!(sb, root, {
        let _w = world(&sb);
        assert_eq!(cli(&sb, &["purge", "--yes"]).0, Some(0));
        let (status, out, _) = cli(&sb, &["purge", "--yes"]);
        assert_eq!((status, out.as_str()), (Some(0), "No empty initiated tasks to purge.\n"));
        assert!(purge_ids(&sb).is_empty());
    });
}

#[test]
fn p18_new_no_attach_without_a_prompt_stays_new_and_purge_removes_it_once_done() {
    with_sandbox!(sb, root, {
        let known: Vec<Value> = tasks(&sb);
        let o = sb.cli(&["new", "--no-attach"]).unwrap();
        assert_eq!(o.status, Some(0), "{}{}", o.stdout, o.stderr);
        let id = poll("the new task", || {
            tasks(&sb)
                .into_iter()
                .find(|t| !known.iter().any(|k| k["id"] == t["id"]))
                .map(|t| t["id"].as_str().unwrap().to_owned())
        });
        assert_eq!(field(&sb, &id, "turn"), "NEW");
        assert!(purge_ids(&sb).is_empty());
        assert_eq!(cli(&sb, &["done", &id]).0, Some(0));
        assert_eq!(field(&sb, &id, "turn"), "NEW");
        assert_eq!(purge_ids(&sb), std::slice::from_ref(&id));
        assert_eq!(cli(&sb, &["purge", "--yes"]).0, Some(0));
        assert!(view(&sb, &id).is_none());
        assert!(tree(&root).is_empty());
    });
}
