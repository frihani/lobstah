use super::*;
use std::cell::RefCell;

const NOW: &str = "2026-01-01T00:04:00Z";

fn args(flags: &[&str], task: &[&str]) -> DeleteArgs {
    DeleteArgs {
        json: flags.contains(&"json"),
        yes: flags.contains(&"yes"),
        task: task.iter().map(|s| (*s).to_owned()).collect(),
    }
}

struct NoRead;

impl Read for NoRead {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        panic!("stdin was read");
    }
}

fn report() -> Value {
    json!({"task_id": "full-id", "title": "l", "needs_confirmation": true, "created_at": "2026-01-01T00:00:00Z",
        "task_path": "", "folder_exists": false, "live": false})
}

type Calls = RefCell<Vec<(String, Value)>>;

fn go(a: &DeleteArgs, input: &str, terminal: Terminal, report: &Value) -> (Result<(), Failure>, String, Vec<Value>) {
    let calls: Calls = RefCell::new(Vec::new());
    let rpc = |m: &str, p: &Value| -> Result<Value, Failure> {
        calls.borrow_mut().push((m.to_owned(), p.clone()));
        Ok(if p["confirm"] == true { json!({"task_id": "full-id", "title": "l"}) } else { report.clone() })
    };
    let mut out = Vec::new(); // no-mut: the command writes here
    let result = if terminal == Terminal::Yes || a.yes {
        run(rpc, &mut input.as_bytes(), &mut out, a, terminal, NOW)
    } else {
        run(rpc, &mut NoRead, &mut out, a, terminal, NOW)
    };
    let sent = calls.borrow().iter().map(|(_, p)| p.clone()).collect();
    (result, String::from_utf8(out).unwrap(), sent)
}

#[test]
fn the_plan_follows_the_task_the_consent_and_the_terminal() {
    let (given, missing) = (Consent::Given, Consent::Missing);
    let (tty, none) = (Terminal::Yes, Terminal::No);
    assert_eq!(plan(Named::No, given, tty), Step::YesNeedsTask);
    assert_eq!(plan(Named::No, missing, tty), Step::NeedTask);
    assert_eq!(plan(Named::No, missing, none), Step::NeedTask);
    assert_eq!(plan(Named::Yes, given, none), Step::Delete);
    assert_eq!(plan(Named::Yes, given, tty), Step::Delete);
    assert_eq!(plan(Named::Yes, missing, tty), Step::Ask);
    assert_eq!(plan(Named::Yes, missing, none), Step::Preview);
}

#[test]
fn no_terminal_and_no_yes_prints_the_report_names_yes_and_reads_nothing() {
    let (result, out, sent) = go(&args(&[], &["l"]), "y\n", Terminal::No, &report());
    let err = result.unwrap_err();
    assert!(err.is::<Usage>() && err.to_string().contains("--yes"), "{err}");
    assert!(
        out.starts_with("Delete \"l\"?\n  0 turn(s) of history, no folder was ever created, started 4m ago\n"),
        "{out}"
    );
    assert_eq!(sent, [json!({"selector": "l"})]);
}

#[test]
fn yes_without_a_task_and_no_task_make_no_call() {
    for (yes, term) in [(true, Terminal::No), (true, Terminal::Yes), (false, Terminal::Yes), (false, Terminal::No)] {
        let (result, out, sent) = go(&args(if yes { &["yes"] } else { &[] }, &[]), "", term, &report());
        assert!(result.unwrap_err().is::<Usage>());
        assert!(out.is_empty() && sent.is_empty());
    }
}

#[test]
fn yes_skips_the_question_and_confirms_by_the_full_id() {
    let (result, out, sent) = go(&args(&["yes"], &["l"]), "", Terminal::No, &report());
    result.unwrap();
    assert_eq!(sent[1], json!({"selector": "full-id", "confirm": true, "force": true}));
    assert_eq!(out, "Deleted \"l\".\nNo folder was ever created.\n");
}

#[test]
fn only_y_or_capital_y_confirms_on_a_terminal() {
    for (input, deleted) in
        [("y\n", true), (" Y \n", true), ("yes\n", false), ("\n", false), ("n\n", false), ("", false)]
    {
        let (result, out, sent) = go(&args(&[], &["l"]), input, Terminal::Yes, &report());
        result.unwrap();
        assert_eq!(sent.len(), if deleted { 2 } else { 1 }, "{input:?}");
        assert!(out.contains("Delete it? [y/N]: "), "{out}");
        assert_eq!(out.contains("Deleted \"l\"."), deleted, "{input:?}");
    }
}

#[test]
fn the_report_names_a_live_session_a_working_turn_and_the_kept_folder() {
    let mut r = report(); // no-mut: fields are set below
    r["task_path"] = json!("/r/l");
    r["folder_exists"] = json!(true);
    r["live"] = json!(true);
    r["working"] = json!(true);
    let text = report_text(&r, NOW);
    assert!(text.contains("folder /r/l, started 4m ago"), "{text}");
    assert!(text.contains("  Claude is working in this task now."), "{text}");
    assert!(text.contains("A live Claude session exists"), "{text}");
    assert!(text.ends_with("  This cannot be undone."), "{text}");
    let (_, out, _) = go(&args(&["yes"], &["l"]), "", Terminal::No, &r);
    assert_eq!(out, "Deleted \"l\".\nThe folder was kept: /r/l\n");
}

#[test]
fn json_prints_the_report_then_the_result_and_only_the_result_with_yes() {
    let (_, out, _) = go(&args(&["yes", "json"], &["l"]), "", Terminal::No, &report());
    let v: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!((v["deleted"].clone(), v["task_id"].clone()), (json!(true), json!("full-id")));
    let (result, out, _) = go(&args(&["json"], &["l"]), "", Terminal::No, &report());
    assert!(result.is_err());
    assert_eq!(serde_json::from_str::<Value>(out.trim()).unwrap()["needs_confirmation"], true);
}

#[test]
fn the_age_has_one_unit() {
    let at = |s: &str| age(s, "2026-01-03T00:00:00Z");
    assert_eq!(at("2026-01-02T23:59:30Z"), "30s ago");
    assert_eq!(at("2026-01-02T23:00:00Z"), "1h ago");
    assert_eq!(at("2025-12-31T00:00:00Z"), "3d ago");
    assert_eq!(at("garbage"), "at garbage");
}

#[test]
fn the_result_names_the_folder_the_daemon_saw_in_the_three_cases() {
    let none = json!({"title": "l", "task_path": "", "folder_exists": false});
    let kept = json!({"title": "l", "task_path": "/r/l", "folder_exists": true});
    let missing = json!({"title": "l", "task_path": "/r/l", "folder_exists": false});
    let old = report();
    assert_eq!(result_text(&old, &none), "Deleted \"l\".\nNo folder was ever created.");
    assert_eq!(result_text(&old, &kept), "Deleted \"l\".\nThe folder was kept: /r/l");
    assert_eq!(result_text(&old, &missing), "Deleted \"l\".\nThe folder /r/l does not exist.");
}

#[test]
fn the_report_and_the_result_agree_for_a_planned_folder_that_was_never_created() {
    let planned =
        json!({"title": "l", "created_at": "2026-01-01T00:00:00Z", "task_path": "/r/l", "folder_exists": false});
    assert!(report_text(&planned, NOW).contains("folder /r/l does not exist"));
    assert!(result_text(&planned, &json!({"title": "l"})).contains("The folder /r/l does not exist."));
    let facts = json!({"title": "l", "task_path": "", "folder_exists": false});
    assert!(report_text(&report(), NOW).contains("no folder was ever created"));
    assert!(result_text(&planned, &facts).contains("No folder was ever created."));
}
