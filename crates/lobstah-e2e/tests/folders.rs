//! Stage 12: the config file and the planned task folder path (spec sections 11 and 21).
//! The daemon plans a path at the first prompt and creates nothing on disk.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the original plans folders another way.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, DoctorOpts, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);
const MARKER: &str = "SECRET-MARKER-7f3a91";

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

/// A tasks root path inside the sandbox. The folder is not created.
fn tasks_root(sb: &Sandbox) -> PathBuf {
    sb.root().join("tasks-root")
}

fn config_with(root: &Path, template: Option<&str>) -> String {
    let t = template.map(|t| format!("  task_directory: '{t}'\n")).unwrap_or_default();
    format!("workspace:\n  tasks: {}\n{t}", root.display())
}

fn row(sb: &Sandbox, id: &str) -> Value {
    let o = sb.cli(&["list", "--json"]).unwrap();
    let rows: Value = serde_json::from_str(&o.stdout).unwrap();
    rows.as_array().unwrap().iter().find(|r| r["id"] == id).cloned().unwrap()
}

fn path_of(sb: &Sandbox, id: &str) -> String {
    row(sb, id)["task_path"].as_str().unwrap().to_owned()
}

fn entries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

/// The creation time parts as `(mm, dd, hh, date)` from `created_at` in `list --json`.
fn parts(created_at: &str) -> (String, String, String, String) {
    (created_at[5..7].into(), created_at[8..10].into(), created_at[11..13].into(), created_at[0..10].into())
}

fn doctor_line(sb: &Sandbox) -> (String, Value) {
    let o = DoctorOpts { path: None, service_dir: Some(sb.root().join("svc")), label_env: Some("acc-folders".into()) };
    let out = sb.doctor(&["doctor", "--json"], &o).unwrap();
    let rows: Value = serde_json::from_str(&out.stdout).unwrap();
    let line = rows.as_array().unwrap().iter().find(|r| r["name"] == "config").cloned().unwrap();
    (format!("{}{}", out.stdout, out.stderr), line)
}

#[test]
fn f01_no_config_file_gives_an_empty_task_path() {
    with_sandbox!(sb, {
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        assert_eq!(field(&sb, &t.id, "title"), "Fix the login bug on the acmeco page.");
        let r = row(&sb, &t.id);
        assert_eq!(r["task_path"], "", "{r}");
        let plain = sb.cli(&["list"]).unwrap();
        assert!(!plain.stdout.contains("task_path"), "{}", plain.stdout);
    });
}

#[test]
fn f02_the_go_template_gives_the_path_from_the_creation_time() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        write_config(&sb, &config_with(&root, Some("{mm}-{dd}_{hh}_{slug}")));
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        let r = row(&sb, &t.id);
        let (mm, dd, hh, _) = parts(r["created_at"].as_str().unwrap());
        let slug = r["slug"].as_str().unwrap();
        assert_eq!(r["task_path"], format!("{}/{mm}-{dd}_{hh}_{slug}", root.display()));
        let plain = sb.cli(&["list"]).unwrap();
        assert!(!plain.stdout.contains(root.to_str().unwrap()), "{}", plain.stdout);
    });
}

#[test]
fn f03_the_default_template_is_date_and_slug() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        write_config(&sb, &config_with(&root, None));
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        let r = row(&sb, &t.id);
        let (_, _, _, date) = parts(r["created_at"].as_str().unwrap());
        assert_eq!(r["task_path"], format!("{}/{date}-{}", root.display(), r["slug"].as_str().unwrap()));
    });
}

#[test]
fn f04_two_tasks_with_the_same_words_get_two_different_paths() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        write_config(&sb, &config_with(&root, Some("{yyyy}-{slug}")));
        let _d = common::started(&sb);
        let (a, b) = (started(&sb, "one"), started(&sb, "two"));
        prompt(&sb, &a, "Same request");
        prompt(&sb, &b, "Same request");
        let (ra, rb) = (row(&sb, &a.id), row(&sb, &b.id));
        let year = &ra["created_at"].as_str().unwrap()[0..4];
        assert_eq!(ra["task_path"], format!("{}/{year}-{}", root.display(), ra["slug"].as_str().unwrap()));
        assert_eq!(rb["task_path"], format!("{}/{year}-same-request-{}", root.display(), short(&b)));
        assert_ne!(ra["task_path"], rb["task_path"]);
    });
}

#[test]
fn f05_a_folder_on_disk_with_that_name_gets_the_short_id() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        write_config(&sb, &config_with(&root, Some("{slug}")));
        std::fs::create_dir_all(root.join("fix-the-login-bug")).unwrap();
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug. Then more.");
        assert_eq!(path_of(&sb, &t.id), format!("{}/fix-the-login-bug-{}", root.display(), short(&t)));
        assert_eq!(entries(&root), ["fix-the-login-bug"]);
    });
}

#[test]
fn f06_nothing_is_created_in_the_tasks_root() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        std::fs::create_dir_all(&root).unwrap();
        write_config(&sb, &config_with(&root, None));
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        assert!(!path_of(&sb, &t.id).is_empty());
        assert!(entries(&root).is_empty(), "{:?}", entries(&root));
    });
}

#[test]
fn f07_a_missing_tasks_root_is_not_created() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        write_config(&sb, &config_with(&root, None));
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        assert!(path_of(&sb, &t.id).starts_with(root.to_str().unwrap()));
        assert!(!root.exists(), "the daemon created the tasks root");
    });
}

#[test]
fn f08_a_bad_template_turns_folders_off_and_tasks_are_still_named() {
    with_sandbox!(sb, {
        write_config(&sb, &config_with(&tasks_root(&sb), Some("{nope}-{slug}")));
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        assert_eq!(field(&sb, &t.id, "title"), "Fix the login bug on the acmeco page.");
        assert_eq!(path_of(&sb, &t.id), "");
    });
}

#[test]
fn f09_a_real_shaped_file_with_other_sections_still_parses() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        let text = format!(
            "# Lobstah config\nversion: 1\nagent:\n  identity: true  # on\n  notes: |\n    tasks: not a key\n    workspace:\n  \
             lists:\n    - one\n    - two: 'a # b: c'\ntelegram:\n  enabled: false\n  token_file: \"~/x # y: z\"\n  chats:\n  - 1\n  - 2\n\
             workspace:\n  root: ~/work/notesbox\n  tasks: \"{}\" # the root\n  task_directory: '{{mm}}-{{dd}}_{{slug}}'\n  extra:\n    deep: 1\n\
             tasks:\n  create_folder: on_demand\n  archive_folder: true\n  archive_dir: '{{tasks}}/archive/{{yyyy}}'\n  rename_folder: true\n\
             other: &a\n  k: 1\ncopy: *a\n",
            root.display()
        );
        write_config(&sb, &text);
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        let r = row(&sb, &t.id);
        let (mm, dd, _, _) = parts(r["created_at"].as_str().unwrap());
        assert_eq!(r["task_path"], format!("{}/{mm}-{dd}_{}", root.display(), r["slug"].as_str().unwrap()));
    });
}

#[test]
fn f10_a_leading_tilde_is_the_home_directory() {
    with_sandbox!(sb, {
        write_config(&sb, "workspace:\n  tasks: ~/kn/tasks\n  task_directory: '{slug}'\n");
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug. Then more.");
        assert_eq!(path_of(&sb, &t.id), format!("{}/h/kn/tasks/fix-the-login-bug", sb.root().display()));
    });
}

fn daemon_logs(sb: &Sandbox) -> String {
    entries(sb.root())
        .into_iter()
        .filter(|n| n.starts_with("daemon"))
        .map(|n| std::fs::read_to_string(sb.root().join(n)).unwrap_or_default())
        .collect()
}

#[test]
fn f11_a_private_value_never_reaches_the_log_doctor_or_list() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        let text = format!("telegram:\n  token: {MARKER}\nagent:\n  memo: '{MARKER}'\n{}", config_with(&root, None));
        write_config(&sb, &text);
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        let (doctor, _) = doctor_line(&sb);
        let list = sb.cli(&["list", "--json"]).unwrap();
        for seen in [daemon_logs(&sb), doctor, list.stdout, list.stderr] {
            assert!(!seen.contains(MARKER), "a private value leaked");
        }
    });
}

#[test]
fn f12_a_private_value_in_a_bad_key_is_not_in_any_error() {
    with_sandbox!(sb, {
        let text = format!(
            "workspace:\n  tasks: /x\n  task_directory: '{MARKER}-{{nope}}'\ntasks:\n  create_folder: {MARKER}\n"
        );
        write_config(&sb, &text);
        let _d = common::started(&sb);
        let (doctor, line) = doctor_line(&sb);
        assert_eq!(line["status"], "warn", "{doctor}");
        assert!(!doctor.contains(MARKER), "{doctor}");
        assert!(!daemon_logs(&sb).contains(MARKER));
    });
}

#[test]
fn f13_doctor_is_ok_with_the_tasks_root_when_the_root_is_a_folder() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        std::fs::create_dir_all(&root).unwrap();
        write_config(&sb, &config_with(&root, None));
        let (_, line) = doctor_line(&sb);
        assert_eq!(line["status"], "ok", "{line}");
        assert!(line["detail"].as_str().unwrap().contains(root.to_str().unwrap()), "{line}");
        assert!(entries(&root).is_empty());
    });
}

#[test]
fn f14_doctor_skips_without_a_file_or_without_a_tasks_root() {
    with_sandbox!(sb, {
        let (_, none) = doctor_line(&sb);
        assert_eq!(none["status"], "skip", "{none}");
        write_config(&sb, "agent:\n  identity: true\n");
        let (_, no_root) = doctor_line(&sb);
        assert_eq!(no_root["status"], "skip", "{no_root}");
    });
}

#[test]
fn f15_doctor_warns_with_key_line_and_fix_and_creates_nothing() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        write_config(&sb, &config_with(&root, Some("{nope}")));
        let (_, bad) = doctor_line(&sb);
        assert_eq!(bad["status"], "warn", "{bad}");
        assert!(bad["detail"].as_str().unwrap().contains("workspace.task_directory at line 3"), "{bad}");
        assert!(!bad["fix"].is_null(), "{bad}");
        write_config(&sb, &config_with(&root, None));
        let (_, missing) = doctor_line(&sb);
        assert_eq!(missing["status"], "warn", "{missing}");
        assert!(missing["detail"].as_str().unwrap().contains("does not exist"), "{missing}");
        assert!(!root.exists(), "doctor created the tasks root");
    });
}

#[test]
fn f16_the_path_survives_a_daemon_restart() {
    with_sandbox!(sb, {
        let root = tasks_root(&sb);
        write_config(&sb, &config_with(&root, None));
        let d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        let before = path_of(&sb, &t.id);
        assert!(!before.is_empty());
        d.stop().unwrap();
        let _again = Daemon::start(&sb).unwrap();
        assert_eq!(path_of(&sb, &t.id), before);
    });
}

#[test]
fn f17_a_task_renamed_before_its_first_prompt_has_no_path() {
    with_sandbox!(sb, {
        write_config(&sb, &config_with(&tasks_root(&sb), None));
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        assert_eq!(sb.cli(&["rename", &t.id, "My own title"]).unwrap().status, Some(0));
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        assert_eq!(field(&sb, &t.id, "title"), "My own title");
        assert_eq!(path_of(&sb, &t.id), "");
    });
}

#[test]
fn f18_a_second_prompt_keeps_the_path() {
    with_sandbox!(sb, {
        write_config(&sb, &config_with(&tasks_root(&sb), None));
        let _d = common::started(&sb);
        let t = started(&sb, "proj");
        prompt(&sb, &t, "First request that names the task.");
        let first = path_of(&sb, &t.id);
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid}));
        poll("WAITING", || (field(&sb, &t.id, "turn") == "WAITING").then_some(()));
        prompt(&sb, &t, "A completely different second request.");
        assert_eq!(path_of(&sb, &t.id), first);
    });
}
