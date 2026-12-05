//! Stage 14: `lobstah keep`, `task.md` and the first prompt.
//! The daemon makes a task folder only for `keep` or `create_folder: always`, under a tasks root inside the sandbox.
//! The first prompt is in `task.md` and in the database by design. It must be in no CLI output, `doctor` or log.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the original makes folders another way.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, DoctorOpts, Sandbox};
use serde_json::{Value, json};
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

fn create(sb: &Sandbox, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let s = |k: &str| r[k].as_str().ok_or(format!("missing {k}: {r}")).unwrap().to_owned();
    let id = s("task_id");
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    Task { id, runtime_id: s("runtime_id"), sid }
}

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

fn started(sb: &Sandbox, name: &str) -> Task {
    let t = create(sb, name);
    hook(
        sb,
        &t,
        &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "transcript_path": "", "source": "startup"}),
    );
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
    t
}

fn prompt(sb: &Sandbox, t: &Task, text: &str) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": text}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

fn short(t: &Task) -> String {
    t.id.replace('-', "").chars().take(6).collect()
}

fn write_config(sb: &Sandbox, text: &str) {
    let dir = sb.root().join("c");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.yaml"), text).unwrap();
}

/// The tasks root, inside the sandbox. `make` creates the directory. The assertion keeps every write in the sandbox.
fn root_in(sb: &Sandbox, name: &str, make: bool) -> PathBuf {
    let root = sb.root().join(name);
    sb.assert_inside(&root).unwrap();
    if make {
        std::fs::create_dir(&root).unwrap();
    }
    root
}

fn config(root: &Path, extra: &str) -> String {
    format!("workspace:\n  tasks: {}\n  task_directory: '{{slug}}'\n{extra}", root.display())
}

/// A sandbox with a tasks root and a config. The caller starts the daemon.
fn setup(sb: &Sandbox, extra: &str) -> PathBuf {
    let root = root_in(sb, "tasks-root", true);
    write_config(sb, &config(&root, extra));
    root
}

fn row(sb: &Sandbox, id: &str) -> Value {
    let o = sb.cli(&["list", "--json"]).unwrap();
    let rows: Value = serde_json::from_str(&o.stdout).unwrap();
    rows.as_array().unwrap().iter().find(|r| r["id"] == id).cloned().unwrap()
}

fn path_of(sb: &Sandbox, id: &str) -> String {
    row(sb, id)["task_path"].as_str().unwrap().to_owned()
}

fn keep(sb: &Sandbox, t: &Task) -> Value {
    let o = sb.cli(&["keep", "--json", &t.id]).unwrap();
    assert_eq!(o.status, Some(0), "{}{}", o.stdout, o.stderr);
    serde_json::from_str(&o.stdout).unwrap()
}

fn md(path: &str) -> String {
    std::fs::read_to_string(Path::new(path).join("task.md")).unwrap()
}

fn entries(dir: &Path) -> Vec<String> {
    let names: std::collections::BTreeSet<String> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    names.into_iter().collect()
}

/// A promoted task: started, then the first prompt.
fn named(sb: &Sandbox, name: &str, text: &str) -> Task {
    let t = started(sb, name);
    prompt(sb, &t, text);
    t
}

fn finish(sb: &Sandbox, verb: &str, t: &Task) {
    let o = sb.cli(&[verb, "--force", &t.id]).unwrap();
    assert_eq!(o.status, Some(0), "{}{}", o.stdout, o.stderr);
}

#[test]
fn k01_keep_makes_the_folder_and_task_md_with_the_first_prompt() {
    with_sandbox!(sb, {
        let root = setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let o = sb.cli(&["keep", &t.id]).unwrap();
        let path = path_of(&sb, &t.id);
        assert_eq!((o.status, o.stdout.as_str()), (Some(0), format!("{path}\n").as_str()), "{}", o.stderr);
        assert_eq!(Path::new(&path).parent().unwrap(), root);
        let at = field(&sb, &t.id, "created_at");
        let want = format!(
            "# {PROMPT}\n\nCreated: {} {} UTC\nOrigin: Desktop\nTask: {}\nStatus: open\n\n## Request\n\n{PROMPT}\n",
            &at[0..10],
            &at[11..16],
            short(&t)
        );
        assert_eq!(md(&path), want);
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o700, 0o700);
        assert_eq!(entries(Path::new(&path)), ["task.md"]);
        assert_eq!(entries(&root).len(), 1);
    });
}

#[test]
fn k02_a_second_keep_changes_nothing() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let first = keep(&sb, &t);
        assert_eq!(first["created"], true, "{first}");
        let path = path_of(&sb, &t.id);
        let (bytes, mtime) =
            (md(&path), std::fs::metadata(Path::new(&path).join("task.md")).unwrap().modified().unwrap());
        std::thread::sleep(Duration::from_millis(1100));
        let second = keep(&sb, &t);
        assert_eq!(second, json!({"task_id": t.id, "task_path": path, "created": false}));
        assert_eq!(md(&path), bytes);
        assert_eq!(std::fs::metadata(Path::new(&path).join("task.md")).unwrap().modified().unwrap(), mtime);
    });
}

#[test]
fn k03_keep_with_the_features_off_fails_and_creates_nothing() {
    with_sandbox!(sb, {
        let root = root_in(&sb, "tasks-root", false);
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let o = sb.cli(&["keep", &t.id]).unwrap();
        assert_eq!(o.status, Some(1), "{}", o.stdout);
        assert!(o.stderr.contains("doctor"), "{}", o.stderr);
        assert!(!root.exists());
    });
}

#[test]
fn k04_a_bad_template_turns_keep_off() {
    with_sandbox!(sb, {
        let root = root_in(&sb, "tasks-root", true);
        write_config(&sb, &format!("workspace:\n  tasks: {}\n  task_directory: '{{nope}}'\n", root.display()));
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let o = sb.cli(&["keep", &t.id]).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(o.stderr.contains("doctor"), "{}", o.stderr);
        assert!(entries(&root).is_empty());
    });
}

#[test]
fn k05_a_missing_root_is_not_created() {
    with_sandbox!(sb, {
        let root = root_in(&sb, "tasks-root", false);
        write_config(&sb, &config(&root, ""));
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let o = sb.cli(&["keep", &t.id]).unwrap();
        assert_eq!(o.status, Some(1));
        assert!(!root.exists(), "the root must not be created");
    });
}

#[test]
fn k06_a_root_that_is_a_symlink_to_a_directory_works() {
    with_sandbox!(sb, {
        let real = root_in(&sb, "real-tasks", true);
        let link = root_in(&sb, "tasks-root", false);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write_config(&sb, &config(&link, ""));
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let k = keep(&sb, &t);
        assert_eq!(k["created"], true, "{k}");
        let path = path_of(&sb, &t.id);
        assert!(path.starts_with(link.to_str().unwrap()));
        assert_eq!(entries(&real).len(), 1);
        assert!(real.join(Path::new(&path).file_name().unwrap()).join("task.md").is_file());
    });
}

#[test]
fn k07_a_symlink_at_the_leaf_is_never_written_through() {
    with_sandbox!(sb, {
        let root = setup(&sb, "");
        let target = root_in(&sb, "elsewhere", true);
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let planned = path_of(&sb, &t.id);
        std::os::unix::fs::symlink(&target, &planned).unwrap();
        let k = keep(&sb, &t);
        let path = path_of(&sb, &t.id);
        assert_eq!(path, format!("{planned}-{}", short(&t)));
        assert_eq!(k["created"], true);
        assert!(entries(&target).is_empty(), "nothing is written through the link");
        assert!(std::fs::symlink_metadata(&planned).unwrap().file_type().is_symlink());
        assert!(Path::new(&path).join("task.md").is_file());
        assert_eq!(entries(&root).len(), 2);
    });
}

#[test]
fn k08_a_foreign_folder_gets_the_suffix_path_and_stays_untouched() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let planned = path_of(&sb, &t.id);
        std::fs::create_dir(&planned).unwrap();
        std::fs::write(Path::new(&planned).join("mine.txt"), "x").unwrap();
        keep(&sb, &t);
        let path = path_of(&sb, &t.id);
        assert_eq!(path, format!("{planned}-{}", short(&t)));
        assert_eq!(entries(Path::new(&planned)), ["mine.txt"]);
        assert!(md(&path).contains(&format!("Task: {}", short(&t))));
    });
}

#[test]
fn k09_a_foreign_task_md_is_not_overwritten() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let planned = path_of(&sb, &t.id);
        std::fs::create_dir(&planned).unwrap();
        let foreign = "# Another\n\nStatus: open\n";
        std::fs::write(Path::new(&planned).join("task.md"), foreign).unwrap();
        let k = keep(&sb, &t);
        assert_eq!(k["created"], true);
        assert_eq!(md(&planned), foreign);
        assert_ne!(path_of(&sb, &t.id), planned);
    });
}

#[test]
fn k10_a_task_with_no_planned_path_gets_one_at_keep() {
    with_sandbox!(sb, {
        let root = setup(&sb, "");
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        assert_eq!(sb.cli(&["rename", &t.id, "Chosen", "name"]).unwrap().status, Some(0));
        prompt(&sb, &t, PROMPT);
        assert_eq!(path_of(&sb, &t.id), "", "a renamed task has no plan");
        let k = keep(&sb, &t);
        let path = path_of(&sb, &t.id);
        assert_eq!(k["task_path"], path.as_str());
        assert!(path.starts_with(root.to_str().unwrap()) && Path::new(&path).join("task.md").is_file());
        let text = md(&path);
        assert!(text.starts_with("# Chosen name\n"), "{text}");
        assert!(!text.contains("## Request"), "a task named before its first prompt has no stored prompt");
    });
}

#[test]
fn k11_keep_uses_the_task_of_the_terminal() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let o = sb.cli_keep(&["keep", "--json"], Some(&t.id)).unwrap();
        assert_eq!(o.status, Some(0), "{}", o.stderr);
        let v: Value = serde_json::from_str(&o.stdout).unwrap();
        assert_eq!((v["task_id"].as_str(), v["created"].as_bool()), (Some(t.id.as_str()), Some(true)));
        let none = sb.cli_keep(&["keep"], None).unwrap();
        assert_eq!(none.status, Some(2), "{}", none.stderr);
    });
}

#[test]
fn k12_done_flips_the_status_and_reopen_flips_it_back() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        keep(&sb, &t);
        let path = path_of(&sb, &t.id);
        let before = md(&path);
        finish(&sb, "done", &t);
        let after = md(&path);
        let done = field(&sb, &t.id, "completed_at");
        let stamp = format!("Completed: {} {} UTC", &done[0..10], &done[11..16]);
        assert_eq!(after, before.replace("Status: open\n", &format!("Status: done\n{stamp}\n")));
        assert_eq!(sb.cli(&["reopen", &t.id]).unwrap().status, Some(0));
        assert_eq!(md(&path), before);
    });
}

#[test]
fn k13_done_with_no_folder_creates_nothing() {
    with_sandbox!(sb, {
        let root = setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        finish(&sb, "done", &t);
        assert!(entries(&root).is_empty());
    });
}

#[test]
fn k14_prompt_lines_that_look_like_header_lines_do_not_break_the_flip() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let _d = common::started(&sb);
        let text = "Fix the login bug.\nStatus: x\n# heading\nStatus: open\nCompleted: never\n## Request";
        let t = named(&sb, "proj", text);
        keep(&sb, &t);
        let path = path_of(&sb, &t.id);
        let tail = md(&path).split_once("## Request\n\n").unwrap().1.to_owned();
        assert_eq!(tail, format!("{text}\n"));
        finish(&sb, "done", &t);
        let after = md(&path);
        assert!(after.contains("Status: done\nCompleted: "), "{after}");
        assert_eq!(after.split_once("## Request\n\n").unwrap().1, tail);
        assert_eq!(after.matches("Status: done").count(), 1);
    });
}

#[test]
fn k15_a_secret_looking_token_is_redacted_in_task_md() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", "Deploy with password=hunter2222 and ghp_abcdefghijklmnop1234 then check the logs.");
        keep(&sb, &t);
        let text = md(&path_of(&sb, &t.id));
        assert!(!text.contains("hunter2222") && !text.contains("ghp_abcdefghijklmnop1234"), "{text}");
        assert!(text.contains("password=[redacted] and [redacted] then check the logs."), "{text}");
        assert!(text.starts_with("# Deploy with password=[redacted]"), "the title is redacted too: {text}");
    });
}

fn files_under(dir: &Path, skip: &[PathBuf], out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if skip.iter().any(|s| p.starts_with(s)) {
            continue;
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            files_under(&p, skip, out);
        } else if e.file_type().is_ok_and(|t| t.is_file()) {
            out.push(p);
        }
    }
}

#[test]
fn k16_the_prompt_is_in_no_cli_output_doctor_or_log() {
    with_sandbox!(sb, {
        let root = setup(&sb, "");
        let _d = common::started(&sb);
        let marker = "PROMPT-MARKER-5c1d0e";
        let t = named(&sb, "proj", &format!("Investigate the importer.\n\nDetail: {marker} is the thing to see."));
        let k = sb.cli(&["keep", &t.id]).unwrap();
        let mut seen = vec![k.stdout, k.stderr]; // no-mut: grows as commands run
        for args in [&["list"][..], &["list", "--json"], &["keep", "--json", &t.id]] {
            let o = sb.cli(args).unwrap();
            seen.extend([o.stdout, o.stderr]);
        }
        let o = DoctorOpts { path: None, service_dir: Some(sb.root().join("svc")), label_env: Some("acc-keep".into()) };
        let d = sb.doctor(&["doctor", "--json"], &o).unwrap();
        seen.extend([d.stdout, d.stderr]);
        assert!(seen.iter().all(|s| !s.contains(marker)));
        // It is in task.md and in the database by design. Every other file in the sandbox must not hold it.
        assert!(md(&path_of(&sb, &t.id)).contains(marker));
        let mut files = Vec::new(); // no-mut: filled by the walk
        files_under(sb.root(), &[root, sb.root().join("s")], &mut files);
        for f in files {
            let bytes = std::fs::read(&f).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(marker), "{}", f.display());
        }
    });
}

#[test]
fn k17_create_folder_always_makes_the_folder_at_the_first_prompt() {
    with_sandbox!(sb, {
        let root = setup(&sb, "tasks:\n  create_folder: always\n");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let path = path_of(&sb, &t.id);
        assert!(path.starts_with(root.to_str().unwrap()));
        assert!(md(&path).contains(&format!("## Request\n\n{PROMPT}\n")));
        assert_eq!(keep(&sb, &t)["created"], false);
        assert_eq!(entries(&root).len(), 1);
    });
}

fn reply(sb: &Sandbox, t: &Task, text: &str) {
    hook(sb, t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": text}));
}

fn offered(sb: &Sandbox, t: &Task) -> String {
    let o = sb.cli_run(&["run", "--list", "--json"], &[("LOBSTAH_TASK_ID", t.id.clone())]).unwrap();
    assert_eq!(o.status, Some(0), "{}", o.stderr);
    o.stdout
}

#[test]
fn k18_archive_deletes_the_replies_and_done_keeps_them() {
    with_sandbox!(sb, {
        let _d = common::started(&sb);
        let (a, b) = (named(&sb, "a", PROMPT), named(&sb, "b", "Check the second thing now."));
        for t in [&a, &b] {
            reply(&sb, t, "Run this:\n! make test");
            assert!(offered(&sb, t).contains("make test"));
        }
        finish(&sb, "done", &a);
        assert!(offered(&sb, &a).contains("make test"), "done keeps the replies");
        finish(&sb, "archive", &b);
        assert_eq!(offered(&sb, &b).trim(), "[]");
        assert!(offered(&sb, &a).contains("make test"));
    });
}

#[test]
fn k19_the_folder_and_task_md_survive_a_daemon_restart() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        keep(&sb, &t);
        let path = path_of(&sb, &t.id);
        let bytes = md(&path);
        d.stop().unwrap();
        let _again = Daemon::start(&sb).unwrap();
        let k = keep(&sb, &t);
        assert_eq!(k, json!({"task_id": t.id, "task_path": path, "created": false}));
        assert_eq!(md(&path), bytes);
    });
}

#[test]
fn k20_a_root_that_is_the_home_directory_is_refused() {
    with_sandbox!(sb, {
        let home = root_in(&sb, "h", false);
        assert!(home.is_dir(), "the sandbox home exists");
        write_config(&sb, &config(&home, ""));
        let before = entries(&home);
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let o = sb.cli(&["keep", &t.id]).unwrap();
        assert_eq!(o.status, Some(1), "{}", o.stdout);
        assert_eq!(entries(&home), before);
    });
}

#[test]
fn k21_a_path_outside_the_current_root_is_planned_again() {
    with_sandbox!(sb, {
        let old = setup(&sb, "");
        let d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        let planned = path_of(&sb, &t.id);
        assert!(planned.starts_with(old.to_str().unwrap()));
        d.stop().unwrap();
        let new = root_in(&sb, "tasks-new", true);
        write_config(&sb, &config(&new, ""));
        let _again = Daemon::start(&sb).unwrap();
        keep(&sb, &t);
        let path = path_of(&sb, &t.id);
        assert!(path.starts_with(new.to_str().unwrap()), "{path}");
        assert!(entries(&old).is_empty(), "nothing is written under the old root");
        assert!(Path::new(&path).join("task.md").is_file());
    });
}

#[test]
fn k22_the_terminal_task_id_matches_exactly_for_keep_and_run_list() {
    with_sandbox!(sb, {
        let root = setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        // The id text is part of the title, so an ordinary selector would match this task.
        for bad in ["login bug", "acmeco", &short(&t)] {
            for args in [&["keep"][..], &["run", "--list"][..]] {
                let o = if args[0] == "keep" {
                    sb.cli_keep(args, Some(bad)).unwrap()
                } else {
                    sb.cli_run(args, &[("LOBSTAH_TASK_ID", bad.to_owned())]).unwrap()
                };
                assert!(o.status.is_some_and(|c| c != 0), "{bad} {args:?}: {}{}", o.stdout, o.stderr);
                assert!(o.stderr.contains("no task has the id"), "{bad} {args:?}: {}", o.stderr);
            }
        }
        assert!(entries(&root).is_empty(), "{:?}", entries(&root));
        let o = sb.cli_keep(&["keep", "--json"], Some(&t.id)).unwrap();
        assert_eq!(o.status, Some(0), "{}{}", o.stdout, o.stderr);
        let got: Value = serde_json::from_str(&o.stdout).unwrap();
        assert_eq!((got["task_id"].as_str(), got["created"].as_bool()), (Some(t.id.as_str()), Some(true)));
        assert_eq!(sb.cli_run(&["run", "--list"], &[("LOBSTAH_TASK_ID", t.id)]).unwrap().status, Some(0));
    });
}

#[test]
fn k23_done_removes_a_stale_temp_file_and_changes_nothing_else() {
    with_sandbox!(sb, {
        setup(&sb, "");
        let _d = common::started(&sb);
        let t = named(&sb, "proj", PROMPT);
        keep(&sb, &t);
        let path = path_of(&sb, &t.id);
        let before = md(&path);
        let stale = Path::new(&path).join("task.md.lobstah-tmp");
        std::fs::write(&stale, "stale\n").unwrap();
        finish(&sb, "done", &t);
        assert!(md(&path).contains("Status: done\n"));
        assert!(!stale.exists());
        assert_eq!(entries(Path::new(&path)), ["task.md"]);
        assert_eq!(md(&path).replace("Status: done\n", "Status: open\n").lines().count(), before.lines().count() + 1);
    });
}
