use super::*;
use std::cell::RefCell;

const NOW: &str = "2026-01-05T00:00:00Z";

struct NoRead;

impl Read for NoRead {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        panic!("stdin was read");
    }
}

fn args(yes: bool) -> PurgeArgs {
    PurgeArgs { json: false, yes }
}

fn first(ids: &[&str]) -> Value {
    let list: Vec<Value> =
        ids.iter().map(|i| json!({"id": i, "title": format!("t-{i}"), "created_at": "2026-01-01T00:00:00Z"})).collect();
    json!({"needs_confirmation": true, "candidates": list})
}

fn go(a: &PurgeArgs, input: &str, terminal: Terminal, ids: &[&str]) -> (Result<(), Failure>, String, Vec<Value>) {
    let calls: RefCell<Vec<Value>> = RefCell::new(Vec::new());
    let rpc = |_: &str, p: &Value| -> Result<Value, Failure> {
        calls.borrow_mut().push(p.clone());
        Ok(if p["confirm"] == true {
            json!({"deleted": [{"task_id": "x", "title": "t"}], "skipped": ["s"], "failed": []})
        } else {
            first(ids)
        })
    };
    let mut out = Vec::new(); // no-mut: the command writes here
    let result = if terminal == Terminal::Yes || a.yes {
        run(rpc, &mut input.as_bytes(), &mut out, a, terminal, NOW)
    } else {
        run(rpc, &mut NoRead, &mut out, a, terminal, NOW)
    };
    let sent = calls.borrow().clone();
    (result, String::from_utf8(out).unwrap(), sent)
}

#[test]
fn the_plan_follows_yes_and_the_terminal() {
    assert_eq!(plan(true, Terminal::No), Step::Purge);
    assert_eq!(plan(true, Terminal::Yes), Step::Purge);
    assert_eq!(plan(false, Terminal::Yes), Step::Ask);
    assert_eq!(plan(false, Terminal::No), Step::Preview);
}

#[test]
fn no_terminal_and_no_yes_lists_names_yes_reads_nothing_and_sends_one_call() {
    let (result, out, sent) = go(&args(false), "y\n", Terminal::No, &["a", "b"]);
    assert!(result.unwrap_err().downcast_ref::<Usage>().is_some());
    assert!(out.starts_with("2 initiated session(s) with no output, eligible for deletion:\n  t-a, started 4d ago"));
    assert!(out.contains("not handled in this version"), "{out}");
    assert_eq!(sent, [json!({"confirm": false, "ids": []})]);
}

#[test]
fn a_y_sends_the_confirmed_call_with_the_listed_full_ids_and_prints_the_counts() {
    let (result, out, sent) = go(&args(false), "y\n", Terminal::Yes, &["a", "b"]);
    result.unwrap();
    assert_eq!(sent[1], json!({"confirm": true, "ids": ["a", "b"]}));
    assert!(out.contains("Purge everything above? [y/N]: "), "{out}");
    assert!(out.ends_with("Purged: 1 deleted, 1 skipped, 0 failed.\n"), "{out}");
}

#[test]
fn anything_but_y_sends_nothing_more() {
    for answer in ["n\n", "\n", "yes please\n", ""] {
        let (result, out, sent) = go(&args(false), answer, Terminal::Yes, &["a"]);
        result.unwrap();
        assert_eq!(sent.len(), 1, "{answer:?}");
        assert!(out.ends_with("Not purged.\n"), "{out}");
    }
}

#[test]
fn yes_sends_the_confirmed_call_without_asking() {
    let (result, out, sent) = go(&args(true), "", Terminal::No, &["a"]);
    result.unwrap();
    assert_eq!(sent[1], json!({"confirm": true, "ids": ["a"]}));
    assert!(!out.contains("[y/N]"), "{out}");
}

#[test]
fn no_candidates_prints_one_line_and_asks_nothing() {
    for terminal in [Terminal::Yes, Terminal::No] {
        let (result, out, sent) = go(&args(false), "", terminal, &[]);
        result.unwrap();
        assert_eq!((out.as_str(), sent.len()), ("No empty initiated tasks to purge.\n", 1));
    }
}

#[test]
fn a_failed_delete_is_named_and_the_command_fails() {
    let rpc = |_: &str, p: &Value| -> Result<Value, Failure> {
        Ok(if p["confirm"] == true {
            json!({"deleted": [], "skipped": [], "failed": [{"task_id": "x", "title": "kept one"}]})
        } else {
            first(&["a"])
        })
    };
    let mut out = Vec::new(); // no-mut: the command writes here
    let result = run(rpc, &mut NoRead, &mut out, &args(true), Terminal::No, NOW);
    assert!(result.is_err());
    assert!(String::from_utf8(out).unwrap().contains("failed, kept: kept one"));
}
