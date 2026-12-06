//! Stage 23: `lobstah remind`, `reminders` and `unremind` (SPEC 68.5 to 68.7), run as child processes against the sandbox daemon.
//! The cases skip when `LOBSTAH_BIN` is unset or `LOBSTAH_ACC_ORIGINAL=1`: the Rust build differs by design (UTC times, `TASK_NOT_FOUND`, Rust texts).
//! Times are UTC in this build (see DESIGN.md). The ambiguous short id is covered by a unit test: two ids rarely share 6 digits.

#![expect(clippy::unwrap_used, reason = "tests may unwrap")]

mod common;

use lobstah_e2e::{Output, Sandbox};
use serde_json::{Value, json};
use std::io::Write;

const WRAP: [&str; 2] = ["scheduled reminder", "do not go looking"];

macro_rules! with_sandbox {
    ($sb:ident, $body:block) => {{
        let Some(bin) = common::bin() else { return };
        if lobstah_e2e::original() {
            let _ = std::io::stderr().write_all(b"skipped: LOBSTAH_ACC_ORIGINAL=1\n");
            return;
        }
        let $sb = common::sandbox(&bin);
        let _argv_log = $sb.install_fake_claude().unwrap();
        let _d = common::started(&$sb);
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

fn ok(o: &Output) -> &str {
    assert_eq!(o.status, Some(0), "{o:?}");
    &o.stdout
}

fn fails(o: &Output) -> &str {
    assert_eq!(o.status, Some(1), "{o:?}");
    assert!(o.stdout.is_empty(), "{o:?}");
    assert!(o.stderr.starts_with("lobstah: "), "{o:?}");
    o.stderr.strip_prefix("lobstah: ").unwrap()
}

fn json_list(sb: &Sandbox, all: bool) -> Vec<Value> {
    let o = if all { cli(sb, &["reminders", "--all", "--json"]) } else { cli(sb, &["reminders", "--json"]) };
    serde_json::from_str::<Vec<Value>>(ok(&o)).unwrap()
}

/// Creates a reminder and returns its short id from the first output line.
fn remind(sb: &Sandbox, args: &[&str]) -> String {
    let all: Vec<&str> = ["remind"].into_iter().chain(args.iter().copied()).collect();
    let o = cli(sb, &all);
    ok(&o).split_whitespace().next().unwrap().to_owned()
}

fn no_wrapper(text: &str) {
    for w in WRAP {
        assert!(!text.contains(w), "{w} in {text:?}");
    }
}

const EMPTY: &str = "no reminders recorded yet\n  record one with: lobstah remind <task> --at <time> \"<prompt>\"\n  or recurring:    lobstah remind <task> --every <rule> \"<prompt>\"\n";

#[test]
fn r01_each_due_form_is_created_and_listed() {
    with_sandbox!(sb, {
        let t = task(&sb, "a");
        let o = cli(&sb, &["remind", &t, "--at", "2099-03-04T05:06", "first", "one"]);
        let lines: Vec<&str> = ok(&o).lines().collect();
        let short = lines[0].split("  ").next().unwrap().to_owned();
        assert_eq!(lines[0], format!("{short}  due 2099-03-04 05:06"));
        assert_eq!(lines[1], "  first one");
        assert_eq!(lines[2], format!("  cancel with: lobstah unremind {short}"));
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(short.len(), 6);
        remind(&sb, &[&t, "--at=2099-03-04 07:08", "second"]);
        remind(&sb, &[&t, "--at", "2099-03-05", "third"]);
        let listed = ok(&cli(&sb, &["reminders"])).to_owned();
        let rows: Vec<Vec<&str>> = listed.lines().map(|l| l.split_whitespace().collect()).collect();
        assert_eq!(&rows[0][..], ["ID", "STATE", "DUE", "RECUR", "TASK", "PROMPT"]);
        let dues: Vec<String> = rows[1..].iter().map(|r| format!("{} {}", r[2], r[3])).collect();
        assert_eq!(dues, ["2099-03-04 05:06", "2099-03-04 07:08", "2099-03-05 00:00"]);
        assert!(rows[1..].iter().all(|r| r[1] == "pending" && r[4] == "-"), "{listed}");
        assert_eq!(rows[1][0], short);
        assert_eq!(&rows[1][6..], ["first", "one"]);
    });
}

#[test]
fn r02_the_wrapper_never_shows_in_any_output() {
    with_sandbox!(sb, {
        let t = task(&sb, "a");
        let made = cli(&sb, &["remind", &t, "--at", "2099-01-01", "  plain words  "]);
        assert!(ok(&made).contains("  plain words\n"), "{made:?}");
        no_wrapper(&made.stdout);
        let human = cli(&sb, &["reminders", "--all"]);
        assert!(ok(&human).contains("plain words"), "{human:?}");
        no_wrapper(&human.stdout);
        let raw = cli(&sb, &["reminders", "--json"]);
        assert!(ok(&raw).contains("\"plain words\""), "{raw:?}");
        no_wrapper(&raw.stdout);
        let rpc = sb.rpc("reminder.list", &json!({})).unwrap();
        assert_eq!(rpc["reminders"][0]["prompt"], "plain words");
        no_wrapper(&rpc.to_string());
    });
}

#[test]
fn r03_a_repeating_reminder_shows_its_rule() {
    with_sandbox!(sb, {
        let t = task(&sb, "a");
        let o = cli(&sb, &["remind", &t, "--every", "daily:09:30", "--keep-open", "standup"]);
        let lines: Vec<&str> = ok(&o).lines().collect();
        assert_eq!(lines[2], "  recurs: daily:09:30", "{lines:?}");
        assert!(lines[0].ends_with(" 09:30"), "{lines:?}");
        let listed = ok(&cli(&sb, &["reminders"])).to_owned();
        let row: Vec<&str> = listed.lines().nth(1).unwrap().split_whitespace().collect();
        assert_eq!((row[1], row[4]), ("pending", "daily:09:30"), "{listed}");
        let at = cli(&sb, &["remind", &t, "--at", "2099-02-03T04:05", "--every", "hourly:8-17", "x"]);
        assert!(ok(&at).contains("due 2099-02-03 04:05\n"), "{at:?}");
        assert!(at.stdout.contains("  recurs: hourly:8-17\n"), "{at:?}");
        let views = json_list(&sb, false);
        assert_eq!(views.iter().filter(|v| v["recur"] == "hourly:8-17").count(), 1);
    });
}

#[test]
fn r04_an_invalid_rule_gives_the_spec_error_and_stores_nothing() {
    with_sandbox!(sb, {
        let t = task(&sb, "a");
        for (rule, want) in [
            ("daily:25:00", "recur \"daily:25:00\": "),
            ("yearly:1", "recur \"yearly:1\": unknown kind \"yearly\" (want daily, weekly, monthly, or hourly)"),
            ("weekly:monday:09:00", "recur \"weekly:monday:09:00\": "),
            ("hourly:9-3", "hourly range \"9-3\" must not wrap past midnight"),
        ] {
            let o = cli(&sb, &["remind", &t, "--every", rule, "p"]);
            let msg = fails(&o).to_owned();
            assert!(msg.contains(want), "{rule}: {msg}");
        }
        let o = cli(&sb, &["remind", &t, "--at", "next week", "p"]);
        assert!(fails(&o).contains("--at \"next week\""), "{o:?}");
        assert_eq!(ok(&cli(&sb, &["reminders", "--all"])), EMPTY);
    });
}

#[test]
fn r05_unremind_by_short_id_then_the_errors() {
    with_sandbox!(sb, {
        let t = task(&sb, "a");
        let keep = remind(&sb, &[&t, "--at", "2099-01-01", "keep"]);
        let gone = remind(&sb, &[&t, "--at", "2099-01-02", "gone"]);
        let o = cli(&sb, &["unremind", &gone]);
        assert_eq!(ok(&o), format!("cancelled {gone}; it will not fire\n"));
        let listed = ok(&cli(&sb, &["reminders", "--all"])).to_owned();
        assert!(listed.contains(&keep) && !listed.contains(&gone), "{listed}");
        let full = sb.rpc("reminder.list", &json!({"all": true})).unwrap();
        assert_eq!(full["reminders"].as_array().unwrap().len(), 1);
        let again = cli(&sb, &["unremind", &gone]);
        let msg = fails(&again);
        assert!(msg.starts_with("reminder already cancelled: "), "{msg}");
        let unknown = cli(&sb, &["unremind", "zzzzzz"]);
        assert_eq!(fails(&unknown), "reminder not found: zzzzzz\n");
        let err = sb.rpc("reminder.cancel", &json!({"id": "zzzzzz"})).unwrap_err();
        assert_eq!(err.code, "TASK_NOT_FOUND");
        let err = sb.rpc("reminder.cancel", &json!({"id": gone})).unwrap_err();
        assert_eq!(err.code, "ALREADY_RESOLVED");
        let usage = cli(&sb, &["unremind"]);
        assert_eq!(usage.status, Some(1), "{usage:?}");
        assert!(usage.stderr.contains("usage: lobstah unremind <id>"), "{usage:?}");
        let two = cli(&sb, &["unremind", &keep, &gone]);
        assert!(fails(&two).starts_with("unremind: unexpected argument"), "{two:?}");
    });
}

#[test]
fn r06_a_reminder_for_a_missing_task_fails() {
    with_sandbox!(sb, {
        let o = cli(&sb, &["remind", "nosuchtask", "--at", "2099-01-01", "p"]);
        assert!(fails(&o).contains("no task matches"), "{o:?}");
        let err = sb
            .rpc("reminder.create", &json!({"selector": "nosuchtask", "prompt": "p", "due_at": "2099-01-01T00:00:00Z"}))
            .unwrap_err();
        assert_eq!(err.code, "TASK_NOT_FOUND");
        assert_eq!(ok(&cli(&sb, &["reminders"])), EMPTY);
        let blank = cli(&sb, &["remind", &task(&sb, "a"), "--at", "2099-01-01", "   "]);
        assert!(fails(&blank).starts_with("usage: lobstah remind"), "{blank:?}");
    });
}

#[test]
fn r07_json_views_omit_empty_fields() {
    with_sandbox!(sb, {
        let t = task(&sb, "a");
        let due = "2099-04-05T06:07:00Z";
        let made = sb.rpc("reminder.create", &json!({"selector": t, "prompt": "p1", "due_at": due})).unwrap();
        let mut keys: Vec<&str> = made.as_object().unwrap().keys().map(String::as_str).collect(); // no-mut: sorted in place
        keys.sort_unstable();
        let mut want = vec!["created_at", "due_at", "id", "prompt", "short_id", "task_id", "task_short_id"]; // no-mut: sorted in place
        if made.get("task_title").is_some() {
            want.push("task_title");
            want.sort_unstable();
        }
        assert_eq!(keys, want, "{made}");
        let list = json_list(&sb, false);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0], made);
        assert_eq!(list[0]["due_at"], due);
        assert_eq!(list[0]["task_id"], t.as_str());
        let rec = remind(&sb, &[&t, "--at", "2099-05-05", "--every", "daily:01:02", "p2"]);
        let views = json_list(&sb, false);
        let with_rule = views.iter().find(|v| v["short_id"] == rec.as_str()).unwrap();
        assert_eq!(with_rule["recur"], "daily:01:02");
        assert!(with_rule.get("cancelled").is_none() && with_rule.get("fired_at").is_none(), "{with_rule}");
        cli(&sb, &["unremind", &rec]);
        assert_eq!(json_list(&sb, true).len(), 1);
    });
}

#[test]
fn r08_empty_list_prints_the_hint_and_json_prints_brackets() {
    with_sandbox!(sb, {
        assert_eq!(ok(&cli(&sb, &["reminders"])), EMPTY);
        assert_eq!(ok(&cli(&sb, &["reminders", "--json"])), "[]\n");
        let bad = cli(&sb, &["reminders", "--bogus"]);
        assert_eq!(fails(&bad), "reminders: unknown argument --bogus\n");
        let flag = cli(&sb, &["remind", "x", "--bogus", "p"]);
        assert!(fails(&flag).starts_with("remind: unknown flag --bogus"), "{flag:?}");
    });
}

#[test]
fn r09_help_of_each_command_exits_zero() {
    with_sandbox!(sb, {
        for (cmd, usage) in [
            ("remind", "usage: lobstah remind"),
            ("reminders", "usage: lobstah reminders"),
            ("unremind", "usage: lobstah unremind"),
        ] {
            for flag in ["--help", "-h"] {
                let o = cli(&sb, &[cmd, flag]);
                assert!(ok(&o).starts_with(usage), "{cmd} {flag}: {o:?}");
            }
        }
    });
}
