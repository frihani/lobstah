//! Stage 11: a task gets its title and slug from the first prompt (spec sections 18 and 20).
//! Every case sends a real `UserPromptSubmit` through `lobstah hook`.
//! Each test skips when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the original names tasks another way.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, DoctorOpts, Sandbox};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(15);

macro_rules! with_sandbox {
    ($sb:ident, $d:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let _argv_log = $sb.install_fake_claude().unwrap();
        let $d = common::started(&$sb);
        $body
    }};
}

struct Task {
    id: String,
    runtime_id: String,
    sid: String,
    tmux: String,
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

fn create(sb: &Sandbox, name: &str) -> Task {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    let s = |k: &str| r[k].as_str().ok_or(format!("missing {k}: {r}")).unwrap().to_owned();
    let id = s("task_id");
    let sid = poll("the session id", || {
        let v = view(sb, &id)?;
        v["claude_session_id"].as_str().map(str::to_owned)
    });
    Task { id, runtime_id: s("runtime_id"), sid, tmux: s("tmux_session") }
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

fn go_live(sb: &Sandbox, t: &Task) {
    hook(
        sb,
        t,
        &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "transcript_path": "", "source": "startup"}),
    );
    poll("LIVE", || (field(sb, &t.id, "runtime") == "LIVE").then_some(()));
}

/// Sends one prompt and waits for the turn to be WORKING, which the same hook sets.
fn prompt(sb: &Sandbox, t: &Task, text: &str) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid, "prompt": text}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

fn short(t: &Task) -> String {
    t.id.replace('-', "").chars().take(6).collect()
}

fn started(sb: &Sandbox, name: &str) -> Task {
    let t = create(sb, name);
    go_live(sb, &t);
    t
}

fn has_session(sb: &Sandbox, name: &str) -> bool {
    sb.tmux(&["has-session", "-t", name]).unwrap().status == Some(0)
}

/// Every regular file under `dir`, read as bytes.
fn files(dir: &Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else if let Ok(bytes) = std::fs::read(&p) {
            out.push((p, bytes));
        }
    }
}

#[test]
fn n01_a_new_task_has_the_directory_title_until_a_prompt() {
    with_sandbox!(sb, _d, {
        let t = create(&sb, "proj");
        assert_eq!(field(&sb, &t.id, "title"), "proj");
        assert_eq!(field(&sb, &t.id, "turn"), "NEW");
        go_live(&sb, &t);
        assert_eq!(field(&sb, &t.id, "title"), "proj");
    });
}

#[test]
fn n02_the_first_prompt_sets_title_and_slug_in_list_json() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page. Then add tests.");
        let o = sb.cli(&["list", "--json"]).unwrap();
        let rows: Value = serde_json::from_str(&o.stdout).unwrap();
        let row = rows.as_array().unwrap().iter().find(|r| r["id"] == t.id.as_str()).unwrap();
        assert_eq!(row["title"], "Fix the login bug on the acmeco page.");
        assert_eq!(row["slug"], "fix-the-login-bug-on-the-acmeco-page");
        assert_eq!(row["turn"], "WORKING");
        let plain = sb.cli(&["list"]).unwrap();
        assert!(plain.stdout.contains("Fix the login bug on the acmeco page."), "{}", plain.stdout);
    });
}

#[test]
fn n03_a_second_prompt_does_not_change_the_title() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        prompt(&sb, &t, "First request that names the task.");
        let slug = field(&sb, &t.id, "slug");
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid}));
        poll("WAITING", || (field(&sb, &t.id, "turn") == "WAITING").then_some(()));
        prompt(&sb, &t, "A completely different second request.");
        assert_eq!(field(&sb, &t.id, "title"), "First request that names the task.");
        assert_eq!(field(&sb, &t.id, "slug"), slug);
    });
}

#[test]
fn n04_a_renamed_task_keeps_the_name_of_the_user() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        assert_eq!(sb.cli(&["rename", &t.id, "My own title"]).unwrap().status, Some(0));
        let slug = field(&sb, &t.id, "slug");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        assert_eq!(field(&sb, &t.id, "title"), "My own title");
        assert_eq!(field(&sb, &t.id, "slug"), slug);
    });
}

#[test]
fn n05_a_slug_that_is_taken_gets_the_short_id() {
    with_sandbox!(sb, _d, {
        let a = started(&sb, "one");
        let b = started(&sb, "two");
        prompt(&sb, &a, "Same words in both prompts");
        prompt(&sb, &b, "Same words in both prompts");
        assert_eq!(field(&sb, &a.id, "slug"), "same-words-in-both-prompts");
        assert_eq!(field(&sb, &b.id, "slug"), format!("same-words-in-both-prompts-{}", short(&b)));
        assert_eq!(field(&sb, &b.id, "title"), "Same words in both prompts");
    });
}

#[test]
fn n06_an_empty_or_marks_only_prompt_names_nothing_and_a_later_prompt_does() {
    with_sandbox!(sb, _d, {
        let a = started(&sb, "one");
        let (title, slug) = (field(&sb, &a.id, "title"), field(&sb, &a.id, "slug"));
        prompt(&sb, &a, "  \n\t  ");
        prompt(&sb, &a, "```\n**");
        assert_eq!((field(&sb, &a.id, "title"), field(&sb, &a.id, "slug")), (title, slug));
        prompt(&sb, &a, "Fix the login bug. Then more.");
        assert_eq!(field(&sb, &a.id, "title"), "Fix the login bug.");
        assert_eq!(field(&sb, &a.id, "slug"), "fix-the-login-bug");
    });
}

#[test]
fn n07_a_long_prompt_is_capped_at_72_characters_and_48_in_the_slug() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        let words: Vec<String> = (0..60).map(|i| format!("word{i}")).collect();
        prompt(&sb, &t, &words.join(" "));
        let title = field(&sb, &t.id, "title");
        assert_eq!(title.chars().count(), 72, "{title}");
        assert!(words.join(" ").starts_with(&title));
        let slug = field(&sb, &t.id, "slug");
        assert!(slug.len() <= 48 && !slug.ends_with('-') && slug.starts_with("word0-word1-"), "{slug}");
    });
}

#[test]
fn n08_non_ascii_text_is_not_cut_inside_a_character() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        let text = format!("Résumé {}", "é".repeat(200));
        prompt(&sb, &t, &text);
        let title = field(&sb, &t.id, "title");
        assert_eq!(title.chars().count(), 72);
        assert!(title.starts_with("Résumé éé") && title.chars().skip(7).all(|c| c == 'é'), "{title}");
        let u = started(&sb, "other");
        prompt(&sb, &u, "Исправить ошибку входа. Потом тесты.");
        assert_eq!(field(&sb, &u.id, "title"), "Исправить ошибку входа.");
        let w = started(&sb, "third");
        prompt(&sb, &w, "日本語のタイトルです。二つ目の文。");
        assert_eq!(field(&sb, &w.id, "title"), "日本語のタイトルです。二つ目の文。");
    });
}

#[test]
fn n09_text_past_the_title_is_in_no_output_title_and_first_prompt_stop_at_4096_and_no_database_holds_text_past_65536() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        let marker = "ZQXMARKERPAST72";
        // `marker` is inside the 4096 byte bound. `far` is past it, so only the `turns` table holds it.
        // `beyond` is past the 65536 byte turn bound and must be in no database file.
        let far = "ZQXMARKERPAST4096";
        let beyond = "ZQXMARKERPAST65536";
        let text = format!("{} {marker} {} {far} {} {beyond}", "a".repeat(80), "b".repeat(4096), "c".repeat(65536));
        prompt(&sb, &t, &text);
        let mut seen = String::new(); // no-mut: output is appended
        for args in [vec!["list"], vec!["list", "--json"], vec!["list", "--all"]] {
            let o = sb.cli(&args).unwrap();
            seen.push_str(&o.stdout);
            seen.push_str(&o.stderr);
        }
        let opts = DoctorOpts {
            path: None,
            service_dir: Some(sb.root().join("svc")),
            label_env: Some("acc-title".to_owned()),
        };
        let doctor = sb.doctor(&["doctor"], &opts).unwrap();
        seen.push_str(&doctor.stdout);
        seen.push_str(&doctor.stderr);
        assert!(![marker, far, beyond].iter().any(|m| seen.contains(m)), "a CLI output has a marker");
        assert_eq!(field(&sb, &t.id, "title").chars().count(), 72);
        let dbp = sb.root().join("s").join("state.db");
        sb.assert_inside(&dbp).unwrap();
        let q = format!("SELECT title, first_prompt FROM tasks WHERE id = '{}'", t.id);
        let o = std::process::Command::new("sqlite3").args(["-readonly", "-json"]).arg(&dbp).arg(q).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let cols: Value = serde_json::from_slice(&o.stdout).unwrap();
        for col in ["title", "first_prompt"] {
            let v = cols[0][col].as_str().unwrap();
            assert!(v.len() <= 4096 && !v.contains(far) && !v.contains(beyond), "{col} holds text past 4096 bytes");
        }
        assert!(cols[0]["first_prompt"].as_str().unwrap().contains(marker), "the first prompt lost its start");
        let mut all = Vec::new(); // no-mut: files fills it
        files(sb.root(), &mut all);
        let mut stored = false; // no-mut: set when a database file holds the first marker
        for (path, bytes) in all {
            let text = String::from_utf8_lossy(&bytes);
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let (db, log) = (name.contains(".db"), name.contains("log"));
            assert!(!log || !text.contains(marker), "{} has the marker", path.display());
            assert!(!log || !text.contains(far), "{} has text past the title", path.display());
            assert!(!(db || log) || !text.contains(beyond), "{} has text past 65536 bytes", path.display());
            stored |= db && text.contains(marker);
        }
        assert!(stored, "the first prompt is not in the database");
    });
}

#[test]
fn n10_the_session_name_stays_and_done_still_ends_the_session() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        assert!(has_session(&sb, &t.tmux));
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        assert_eq!(field(&sb, &t.id, "tmux_session"), t.tmux);
        assert!(has_session(&sb, &t.tmux), "the session was renamed");
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid}));
        poll("WAITING", || (field(&sb, &t.id, "turn") == "WAITING").then_some(()));
        let done = sb.cli(&["done", &t.id]).unwrap();
        assert_eq!(done.status, Some(0), "{}{}", done.stdout, done.stderr);
        poll("the session to end", || (!has_session(&sb, &t.tmux)).then_some(()));
        assert_eq!(field(&sb, &t.id, "lifecycle"), "DONE");
        assert_eq!(field(&sb, &t.id, "title"), "Fix the login bug on the acmeco page.");
    });
}

#[test]
fn n11_a_slash_command_prompt_names_nothing_and_the_next_prompt_does() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        prompt(&sb, &t, "/retitle foo");
        assert_eq!(field(&sb, &t.id, "title"), "proj");
        assert!(field(&sb, &t.id, "slug").starts_with("proj"));
        prompt(&sb, &t, "Now a real prompt for the task.");
        assert_eq!(field(&sb, &t.id, "title"), "Now a real prompt for the task.");
    });
}

#[test]
fn n12_a_prompt_event_without_text_keeps_the_provisional_title() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        prompt_without_text(&sb, &t);
        assert_eq!(field(&sb, &t.id, "title"), "proj");
        prompt(&sb, &t, "Now a real prompt for the task.");
        assert_eq!(field(&sb, &t.id, "title"), "Now a real prompt for the task.");
    });
}

fn prompt_without_text(sb: &Sandbox, t: &Task) {
    hook(sb, t, &json!({"hook_event_name": "UserPromptSubmit", "session_id": t.sid}));
    poll("WORKING", || (field(sb, &t.id, "turn") == "WORKING").then_some(()));
}

#[test]
fn n13_other_events_never_change_the_title() {
    with_sandbox!(sb, _d, {
        let t = started(&sb, "proj");
        hook(&sb, &t, &json!({"hook_event_name": "Stop", "session_id": t.sid, "prompt": "Sneaky text that is long"}));
        hook(
            &sb,
            &t,
            &json!({"hook_event_name": "SessionStart", "session_id": t.sid, "prompt": "Sneaky text that is long"}),
        );
        assert_eq!(field(&sb, &t.id, "title"), "proj");
    });
}

#[test]
fn n14_the_title_survives_a_daemon_restart() {
    with_sandbox!(sb, d, {
        let t = started(&sb, "proj");
        prompt(&sb, &t, "Fix the login bug on the acmeco page.");
        drop(d);
        let _again: Daemon<'_> = common::started(&sb);
        assert_eq!(field(&sb, &t.id, "title"), "Fix the login bug on the acmeco page.");
        prompt(&sb, &t, "Another request after the restart.");
        assert_eq!(field(&sb, &t.id, "title"), "Fix the login bug on the acmeco page.");
    });
}
