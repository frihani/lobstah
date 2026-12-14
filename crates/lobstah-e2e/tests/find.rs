//! Stage 22: `lobstah find` (SPEC 72.8), run as a child process against the daemon of the sandbox.
//! The cases skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the Go original words some output in other ways.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Output, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);
const OPEN: char = '\u{1}';
const CLOSE: char = '\u{2}';
const ESC: char = '\u{1b}';

macro_rules! with_sandbox {
    ($sb:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let _argv_log = $sb.install_fake_claude().unwrap();
        let root = $sb.root().join("tasks-root");
        $sb.assert_inside(&root).unwrap();
        std::fs::create_dir(&root).unwrap();
        let cfg = $sb.root().join("c");
        std::fs::create_dir_all(&cfg).unwrap();
        let text = format!("workspace:\n  tasks: {}\n  task_directory: '{{slug}}'\n", root.display());
        std::fs::write(cfg.join("config.yaml"), text).unwrap();
        let _d = common::started(&$sb);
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

fn hook(sb: &Sandbox, t: &Task, payload: &Value) {
    assert_eq!(sb.hook(&t.id, &t.runtime_id, payload).unwrap(), Some(0));
}

/// A task with a live session and one finished turn.
fn task_with_turn(sb: &Sandbox, name: &str, prompt: &str, reply: &str) {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let id = r["task_id"].as_str().unwrap().to_owned();
    let sid = poll("the session id", || view(sb, &id)?["claude_session_id"].as_str().map(str::to_owned));
    let t = Task { id, runtime_id: r["runtime_id"].as_str().unwrap().to_owned(), sid };
    let start =
        json!({"hook_event_name": "SessionStart", "session_id": t.sid, "transcript_path": "", "source": "startup"});
    hook(sb, &t, &start);
    poll("LIVE", || (view(sb, &t.id)?["runtime"] == "LIVE").then_some(()));
    hook(sb, &t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": prompt}));
    hook(sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "last_assistant_message": reply}));
}

fn find(sb: &Sandbox, args: &[&str]) -> Output {
    let all: Vec<&str> = ["find"].into_iter().chain(args.iter().copied()).collect();
    sb.cli(&all).unwrap()
}

fn code(o: &Output) -> Option<i32> {
    o.status
}

/// Lines of the output that start a hit: they do not begin with the 11 space indent.
fn heads(o: &Output) -> Vec<&str> {
    o.stdout.lines().filter(|l| !l.starts_with("           ")).collect()
}

fn no_control(text: &str) {
    assert!(
        !text.contains(OPEN) && !text.contains(CLOSE) && !text.contains(ESC) && !text.contains('\u{7}'),
        "{text:?}"
    );
}

#[test]
fn g01_a_hit_prints_three_lines_with_no_marker_and_no_escape_on_a_pipe() {
    with_sandbox!(sb, {
        task_with_turn(&sb, "a", "please inspect the zanzibar module", "the quokka handler was slow");
        let o = find(&sb, &["zanzibar"]);
        assert_eq!(code(&o), Some(0), "{}", o.stderr);
        no_control(&o.stdout);
        let lines: Vec<&str> = o.stdout.lines().collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("prompt     "), "{}", lines[0]);
        assert!(lines[1].starts_with("           ") && lines[1].contains("zanzibar"), "{}", lines[1]);
        let date = &lines[0][11..21];
        assert!(date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-', "{date}");
    });
}

#[test]
fn g02_json_prints_the_daemon_result_with_no_marker() {
    with_sandbox!(sb, {
        task_with_turn(&sb, "a", "please inspect the zanzibar module", "the quokka handler was slow");
        let o = find(&sb, &["--json", "zanzibar"]);
        assert_eq!(code(&o), Some(0), "{}", o.stderr);
        no_control(&o.stdout);
        let v: Value = serde_json::from_str(&o.stdout).unwrap();
        let hit = &v["hits"][0];
        assert_eq!(hit["kind"], "prompt");
        assert!(hit["title"].is_string() && hit["score"].is_number() && hit["snippet"].is_string(), "{v}");
        assert!(v["index_rows"].as_u64().unwrap() >= 2 && v.get("index_empty").is_none(), "{v}");
    });
}

#[test]
fn g03_no_hit_prints_the_nothing_matched_line_and_exits_0() {
    with_sandbox!(sb, {
        task_with_turn(&sb, "a", "please inspect the zanzibar module", "the quokka handler was slow");
        let o = find(&sb, &["nosuchwordanywhere", "else"]);
        assert_eq!(code(&o), Some(0), "{}", o.stderr);
        assert_eq!(o.stdout, "nothing matched \"nosuchwordanywhere else\" in 2 indexed rows\n");
    });
}

#[test]
fn g04_an_invalid_query_prints_the_daemon_message_and_exits_1() {
    with_sandbox!(sb, {
        task_with_turn(&sb, "a", "please inspect the zanzibar module", "the quokka handler was slow");
        let o = find(&sb, &["\"open phrase"]);
        assert_eq!(code(&o), Some(1));
        assert!(o.stdout.is_empty(), "{}", o.stdout);
        assert!(o.stderr.contains("is not a valid search:") && o.stderr.starts_with("lobstah: "), "{}", o.stderr);
    });
}

#[test]
fn g11_an_invalid_query_with_an_escape_byte_leaves_no_escape_on_stderr() {
    with_sandbox!(sb, {
        task_with_turn(&sb, "a", "please inspect the zanzibar module", "the quokka handler was slow");
        let query = format!("{ESC}[31mred \"open");
        let o = find(&sb, &[&query]);
        assert_eq!(code(&o), Some(1), "{}", o.stderr);
        assert!(o.stdout.is_empty(), "{}", o.stdout);
        assert!(o.stderr.contains("is not a valid search:") && o.stderr.starts_with("lobstah: "), "{:?}", o.stderr);
        assert!(!o.stderr.as_bytes().contains(&0x1b), "{:?}", o.stderr);
    });
}

#[test]
fn g05_limit_cuts_the_hits_and_a_bad_limit_is_refused() {
    with_sandbox!(sb, {
        for n in 0..3 {
            task_with_turn(&sb, &format!("t{n}"), &format!("mango plan {n}"), "ok");
        }
        assert_eq!(heads(&find(&sb, &["mango"])).len(), 3);
        for flags in [vec!["--limit", "1"], vec!["-n", "1"], vec!["--limit=1"]] {
            let args: Vec<&str> = flags.into_iter().chain(["mango"]).collect();
            let o = find(&sb, &args);
            assert_eq!(code(&o), Some(0), "{}", o.stderr);
            assert_eq!(heads(&o).len(), 1, "{args:?}");
        }
        for bad in ["0", "-2", "abc"] {
            let o = find(&sb, &["--limit", bad, "mango"]);
            assert_eq!(code(&o), Some(1));
            assert_eq!(o.stderr, format!("lobstah: find: --limit \"{bad}\" is not a positive number\n"));
        }
        let o = find(&sb, &["mango", "--limit"]);
        assert_eq!((code(&o), o.stderr.as_str()), (Some(1), "lobstah: find: --limit needs a value\n"));
    });
}

#[test]
fn g06_reindex_rebuilds_first_and_reports_on_stderr() {
    with_sandbox!(sb, {
        task_with_turn(&sb, "a", "please inspect the zanzibar module", "the quokka handler was slow");
        let o = find(&sb, &["--reindex", "zanzibar"]);
        assert_eq!(code(&o), Some(0), "{}", o.stderr);
        assert_eq!(o.stderr, "indexed 2 rows from 2 turns and 0 documents\n");
        assert_eq!(heads(&o).len(), 1, "{}", o.stdout);
        let j = find(&sb, &["--reindex", "--json", "zanzibar"]);
        assert!(j.stderr.is_empty(), "{}", j.stderr);
        assert!(serde_json::from_str::<Value>(&j.stdout).is_ok());
    });
}

#[test]
fn g07_a_stored_escape_sequence_never_reaches_the_output() {
    with_sandbox!(sb, {
        let evil = format!("hostile {ESC}[31mred{ESC}]0;pwned\u{7} {OPEN}x{CLOSE} \r tail");
        task_with_turn(&sb, "a", &evil, "done");
        let o = find(&sb, &["hostile"]);
        assert_eq!(code(&o), Some(0), "{}", o.stderr);
        assert!(o.stdout.contains("hostile"), "{}", o.stdout);
        no_control(&o.stdout);
        assert!(!o.stdout.contains('\r'));
    });
}

#[test]
fn g08_no_query_is_a_usage_error_and_help_and_flags_follow_the_spec() {
    with_sandbox!(sb, {
        let o = find(&sb, &[]);
        assert_eq!(code(&o), Some(2));
        assert!(o.stderr.contains("usage: lobstah find") && o.stdout.is_empty(), "{}", o.stderr);
        assert_eq!(code(&find(&sb, &["--limit", "3"])), Some(2));
        for flag in ["--help", "-h"] {
            let h = find(&sb, &[flag]);
            assert_eq!(code(&h), Some(0));
            assert!(h.stdout.starts_with("usage: lobstah find") && h.stderr.is_empty());
        }
        let u = find(&sb, &["--nope", "a"]);
        assert_eq!((code(&u), u.stderr.as_str()), (Some(1), "lobstah: find: unknown flag --nope\n"));
    });
}

#[test]
fn g09_an_empty_index_warns_on_stderr_and_scans_the_task_tree() {
    with_sandbox!(sb, {
        let o = find(&sb, &["anything"]);
        assert_eq!(code(&o), Some(0), "{}", o.stderr);
        assert!(o.stderr.starts_with("no search index yet"), "{}", o.stderr);
        assert!(o.stderr.contains("scanning the task tree instead"), "{}", o.stderr);
        assert_eq!(o.stdout, "nothing matched \"anything\" in the task tree\n");
    });
}

#[test]
fn g10_no_daemon_falls_back_to_the_scan_and_fails_with_no_task_directory() {
    let Some(bin) = common::bin() else { return };
    if lobstah_e2e::original() {
        let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
        return;
    }
    let sb = common::sandbox(&bin);
    let o = sb.cli_free(&["find", "anything"], &[]).unwrap();
    assert_eq!(code(&o), Some(1), "{}", o.stderr);
    assert!(o.stdout.is_empty(), "{}", o.stdout);
    assert_eq!(
        o.stderr,
        "the daemon is not running; scanning the task tree instead\nlobstah: find: no task directory configured\n"
    );
}
