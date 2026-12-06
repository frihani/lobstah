//! Stage 23, second file: delete, control bytes, daemon log and restart for reminders. Skips like `reminders.rs`: the Rust build differs from the Go original by design (UTC times, `TASK_NOT_FOUND`, Rust texts).

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Daemon, Output, Sandbox};
use serde_json::{Value, json};
use std::io::Write;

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

fn task(sb: &Sandbox, name: &str) -> String {
    let cwd = sb.root().join("w").join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let r = sb.rpc("task.create", &json!({"origin": "desktop", "cwd": cwd.to_string_lossy()})).unwrap();
    r["task_id"].as_str().unwrap().to_owned()
}

fn cli(sb: &Sandbox, args: &[&str]) -> Output {
    sb.cli(args).unwrap()
}

fn list(sb: &Sandbox) -> Vec<Value> {
    let o = cli(sb, &["reminders", "--all", "--json"]);
    assert_eq!(o.status, Some(0), "{o:?}");
    serde_json::from_str(&o.stdout).unwrap()
}

fn no_control(text: &str) {
    assert!(!text.contains(['\u{1b}', '\u{7}', '\r']), "{text:?}");
}

fn daemon_logs(sb: &Sandbox) -> String {
    let mut all = String::new(); // no-mut: the text grows
    for e in std::fs::read_dir(sb.root()).unwrap().flatten() {
        if e.file_name().to_string_lossy().starts_with("daemon") {
            all.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    all
}

#[test]
fn r10_deleting_a_task_drops_its_reminders() {
    with_sandbox!(sb, {
        let _d = common::started(&sb);
        let (a, b) = (task(&sb, "a"), task(&sb, "b"));
        cli(&sb, &["remind", &a, "--at", "2099-01-01", "on a"]);
        cli(&sb, &["remind", &b, "--at", "2099-01-02", "on b"]);
        assert_eq!(list(&sb).len(), 2);
        let o = cli(&sb, &["delete", &a, "--yes"]);
        assert_eq!(o.status, Some(0), "{o:?}");
        let left = list(&sb);
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(left[0]["prompt"], "on b");
        let o = cli(&sb, &["delete", &b, "--yes"]);
        assert_eq!(o.status, Some(0), "{o:?}");
        let human = cli(&sb, &["reminders", "--all"]);
        assert_eq!(human.status, Some(0), "{human:?}");
        assert!(human.stdout.starts_with("no reminders recorded yet"), "{human:?}");
    });
}

#[test]
fn r11_control_bytes_never_reach_the_human_output() {
    with_sandbox!(sb, {
        let _d = common::started(&sb);
        let t = task(&sb, "a");
        let prompt = "red\u{1b}[31mtext\u{7}bell\rreturn";
        let made = cli(&sb, &["remind", &t, "--at", "2099-01-01", prompt]);
        assert_eq!(made.status, Some(0), "{made:?}");
        no_control(&made.stdout);
        assert!(made.stdout.contains("text"), "{made:?}");
        let human = cli(&sb, &["reminders"]);
        no_control(&human.stdout);
        assert!(human.stdout.contains("bell"), "{human:?}");
        let stored = list(&sb);
        assert!(stored[0]["prompt"].as_str().unwrap().contains('\u{1b}'), "the daemon keeps the text as typed");
        let rule = cli(&sb, &["remind", &t, "--every", "da\u{1b}[31mily\u{7}", "p"]);
        assert_eq!(rule.status, Some(1), "{rule:?}");
        assert!(rule.stderr.contains("unknown kind"), "{rule:?}");
        no_control(&rule.stderr);
        let id = cli(&sb, &["unremind", "ab\u{1b}[31mcd\u{7}ef\r"]);
        assert_eq!(id.status, Some(1), "{id:?}");
        assert!(id.stderr.contains("reminder not found"), "{id:?}");
        no_control(&id.stderr);
        let task_err = cli(&sb, &["remind", "no\u{1b}[31msuch\u{7}", "--at", "2099-01-01", "p"]);
        assert_eq!(task_err.status, Some(1), "{task_err:?}");
        no_control(&task_err.stderr);
        let two = cli(&sb, &["unremind", "a", "b\u{1b}[0m"]);
        assert_eq!(two.status, Some(1), "{two:?}");
        assert!(two.stderr.contains("unexpected argument"), "{two:?}");
        no_control(&two.stderr);
    });
}

#[test]
fn r12_the_daemon_log_holds_no_reminder_text() {
    with_sandbox!(sb, {
        let _d = common::started(&sb);
        let t = task(&sb, "a");
        let o = cli(&sb, &["remind", &t, "--at", "2099-01-01", "secret-remind-marker-41"]);
        assert_eq!(o.status, Some(0), "{o:?}");
        cli(&sb, &["remind", "nosuch-marker-42", "--at", "2099-01-01", "secret-remind-marker-43"]);
        cli(&sb, &["remind", &t, "--every", "bad-marker-44", "secret-remind-marker-45"]);
        cli(&sb, &["unremind", "id-marker-46"]);
        cli(&sb, &["reminders", "--all"]);
        let short = list(&sb)[0]["short_id"].as_str().unwrap().to_owned();
        cli(&sb, &["unremind", &short]);
        let files = std::fs::read_dir(sb.root())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("daemon"))
            .count();
        assert!(files >= 2, "the daemon out and err files are missing");
        let log = daemon_logs(&sb);
        for m in ["marker-41", "marker-42", "marker-43", "marker-44", "marker-45", "marker-46", short.as_str()] {
            assert!(!log.contains(m), "the log holds {m}");
        }
    });
}

#[test]
fn r13_reminders_survive_a_daemon_restart() {
    with_sandbox!(sb, {
        let d = common::started(&sb);
        let t = task(&sb, "a");
        cli(&sb, &["remind", &t, "--at", "2099-01-01", "before restart"]);
        cli(&sb, &["remind", &t, "--every", "daily:01:02", "repeating"]);
        let before = list(&sb);
        d.stop().unwrap();
        let _again = Daemon::start(&sb).unwrap();
        let after = list(&sb);
        assert_eq!(after.len(), 2, "{after:?}");
        assert_eq!(after, before);
        let human = cli(&sb, &["reminders"]);
        assert!(human.stdout.contains("before restart") && human.stdout.contains("daily:01:02"), "{human:?}");
        let short = after[0]["short_id"].as_str().unwrap();
        assert_eq!(cli(&sb, &["unremind", short]).status, Some(0));
    });
}
