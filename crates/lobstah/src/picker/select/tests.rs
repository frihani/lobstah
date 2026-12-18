use super::*;
use std::cell::RefCell;

fn it(label: &str, cols: &[&str]) -> Item {
    Item { label: label.to_owned(), columns: cols.iter().map(|c| (*c).to_owned()).collect() }
}

fn three() -> Vec<Item> {
    vec![it("alpha", &["WORKING", "5m"]), it("b", &["IDLE", "2h"]), it("gamma", &["IDLE", "3d"])]
}

fn choose(input: &str, items: &[Item], pre: usize) -> (Result<Option<usize>, Failure>, String) {
    let mut out = Vec::new(); // no-mut: the selector writes here
    let got = select_line(&mut input.as_bytes(), &mut out, "Pick?", items, pre);
    (got, String::from_utf8_lossy(&out).into_owned())
}

#[test]
fn the_line_selector_prints_the_prompt_the_rows_and_the_choose_line() {
    let (got, out) = choose("2\n", &three(), 0);
    assert_eq!(got.unwrap(), Some(1));
    assert_eq!(
        out,
        "Pick?\n   1) alpha  WORKING  5m\n   2) b  IDLE     2h\n   3) gamma  IDLE     3d\nChoose 1-3 [1]: "
    );
}

#[test]
fn the_line_selector_parses_a_number_an_empty_line_zero_text_and_the_end_of_input() {
    for (input, want) in [("2\n", Some(1)), ("  3  \n", Some(2)), ("\n", Some(2)), ("1", Some(0)), ("", None)] {
        assert_eq!(choose(input, &three(), 2).0.unwrap(), want, "{input:?}");
    }
    for bad in ["0", "x", "4", "-1", "1.5"] {
        let e = choose(&format!("{bad}\n"), &three(), 0).0.unwrap_err().to_string();
        assert_eq!(e, format!("{bad:?} is not a choice between 1 and 3"));
    }
}

#[test]
fn the_choose_line_shows_the_preselect_and_a_wild_preselect_falls_back_to_one() {
    assert!(choose("\n", &three(), 1).1.ends_with("Choose 1-3 [2]: "));
    let (got, out) = choose("\n", &three(), 9);
    assert_eq!(got.unwrap(), Some(0));
    assert!(out.ends_with("[1]: "));
}

#[test]
fn no_row_is_an_error_and_one_row_is_chosen_without_output() {
    assert_eq!(choose("", &[], 0).0.unwrap_err().to_string(), "nothing to choose from");
    let (got, out) = choose("", &three()[..1], 0);
    assert_eq!(got.unwrap(), Some(0));
    assert_eq!(out, "");
}

fn task(id: &str, title: &str, lifecycle: &str, updated: &str) -> Value {
    json!({"id": id, "title": title, "lifecycle": lifecycle, "turn": "WAITING", "runtime": "LIVE", "tmux_alive": true, "updated_at": updated})
}

fn listing() -> Value {
    json!({"tasks": [
        task("a", "Old", "OPEN", "2026-01-01T00:00:00Z"),
        task("b", "New", "OPEN", "2026-01-01T00:10:00Z"),
        task("c", "Finished", "DONE", "2026-01-01T00:05:00Z"),
        task("d", "Filed", "ARCHIVED", "2026-01-01T00:06:00Z"),
    ]})
}

const NOW: i64 = 1_767_225_600 + 3600;

fn pick(kind: Pick, list: &Value, input: &str, current: &str) -> (Result<Option<Value>, Failure>, String, Vec<Value>) {
    let seen = RefCell::new(Vec::new());
    let rpc = |m: &str, p: &Value| -> Result<Value, Failure> {
        assert_eq!(m, "task.list");
        seen.borrow_mut().push(p.clone());
        Ok(list.clone())
    };
    let mut out = Vec::new(); // no-mut: the picker writes here
    let got = pick_task(kind, rpc, &mut input.as_bytes(), &mut out, NOW, current);
    (got, String::from_utf8_lossy(&out).into_owned(), seen.into_inner())
}

fn id_of(got: Result<Option<Value>, Failure>) -> Option<String> {
    got.unwrap().map(|t| t["id"].as_str().unwrap_or("").to_owned())
}

#[test]
fn done_offers_only_open_tasks_newest_activity_first() {
    let (got, out, seen) = pick(Pick::Done, &listing(), "1\n", "");
    assert_eq!(seen, [json!({"all": false})]);
    assert_eq!(id_of(got).as_deref(), Some("b"));
    assert!(out.starts_with("Mark which task done?\n   1) New  WAITING  50m\n   2) Old  WAITING  1h\n"), "{out}");
    assert!(!out.contains("Finished") && !out.contains("Filed"));
}

#[test]
fn archive_and_reopen_offer_done_and_archived_with_the_lowercase_lifecycle() {
    for (kind, prompt) in [(Pick::Archive, "Archive which task?"), (Pick::Reopen, "Reopen which task?")] {
        let (got, out, seen) = pick(kind, &listing(), "2\n", "");
        assert_eq!(seen, [json!({"all": true})]);
        assert_eq!(id_of(got).as_deref(), Some("d"), "daemon order, not sorted");
        assert!(
            out.starts_with(&format!("{prompt}\n   1) Finished  done      55m\n   2) Filed  archived  54m\n")),
            "{out}"
        );
        assert!(!out.contains("Old") && !out.contains("New"));
    }
}

#[test]
fn stop_esc_and_delete_use_their_prompts_and_scopes() {
    for (kind, prompt, count) in [
        (Pick::Stop, "Stop Claude for which task?", 2),
        (Pick::Esc, "Interrupt Claude for which task?", 2),
        (Pick::Delete, "Delete which task?", 4),
    ] {
        let (_, out, seen) = pick(kind, &listing(), "\n", "");
        assert_eq!(seen, [json!({"all": true})]);
        assert!(out.starts_with(&format!("{prompt}\n")), "{out}");
        assert_eq!(out.lines().filter(|l| l.contains(") ")).count(), count, "{out}");
    }
    let (_, out, _) = pick(Pick::Stop, &listing(), "\n", "");
    assert!(out.contains("Old  WAITING  LIVE  1h"), "{out}");
}

#[test]
fn zero_candidates_give_the_exact_empty_text_for_each_command() {
    let none = json!({"tasks": [task("c", "Finished", "DONE", "2026-01-01T00:05:00Z")]});
    let only_open = json!({"tasks": [task("a", "Old", "OPEN", "2026-01-01T00:00:00Z")]});
    let start = "there are no open tasks. Run `lobstah` in a project directory to start one";
    let cases = [
        (Pick::Done, &none, "there are no open tasks"),
        (Pick::Stop, &none, start),
        (Pick::Esc, &none, start),
        (Pick::Delete, &json!({"tasks": []}), start),
        (Pick::Archive, &only_open, "there are no finished tasks"),
        (Pick::Reopen, &json!({}), "there are no finished tasks"),
    ];
    for (kind, list, want) in cases {
        let (got, out, _) = pick(kind, list, "1\n", "");
        assert_eq!(got.unwrap_err().to_string(), want, "{kind:?}");
        assert_eq!(out, "", "no screen before the error");
    }
}

#[test]
fn one_candidate_is_returned_with_no_output() {
    let one = json!({"tasks": [task("a", "Old", "OPEN", "2026-01-01T00:00:00Z")]});
    let (got, out, _) = pick(Pick::Done, &one, "", "");
    assert_eq!(id_of(got).as_deref(), Some("a"));
    assert_eq!(out, "");
}

#[test]
fn done_starts_on_the_task_of_the_environment_and_the_last_match_wins() {
    let (got, out, _) = pick(Pick::Done, &listing(), "\n", "a");
    assert_eq!(id_of(got).as_deref(), Some("a"));
    assert!(out.ends_with("Choose 1-2 [2]: "), "{out}");
    let (got, _, _) = pick(Pick::Done, &listing(), "\n", "zzz");
    assert_eq!(id_of(got).as_deref(), Some("b"));
    let (got, _, _) = pick(Pick::Archive, &listing(), "\n", "d");
    assert_eq!(id_of(got).as_deref(), Some("c"), "only done preselects");
    let twice = json!({"tasks": [task("a", "X", "OPEN", "2026-01-01T00:00:00Z"), task("a", "Y", "OPEN", "2026-01-01T00:00:00Z")]});
    let (_, out, _) = pick(Pick::Done, &twice, "\n", "a");
    assert!(out.ends_with("[2]: "), "{out}");
}

#[test]
fn a_cancel_is_none_with_no_error_text() {
    let (got, out, _) = pick(Pick::Done, &listing(), "", "");
    assert!(got.unwrap().is_none());
    assert!(out.ends_with("Choose 1-2 [1]: ") && !out.contains("error"), "{out}");
}

#[test]
fn a_long_title_is_cut_to_44_runes() {
    let long = "é".repeat(60);
    let list = json!({"tasks": [task("a", &long, "OPEN", "2026-01-01T00:00:00Z"), task("b", "s", "OPEN", "2026-01-01T00:00:00Z")]});
    let (_, out, _) = pick(Pick::Done, &list, "\n", "");
    let cut = format!("{}…", "é".repeat(43));
    assert!(out.contains(&format!("1) {cut}  ")) || out.contains(&format!("2) {cut}  ")), "{out}");
}
