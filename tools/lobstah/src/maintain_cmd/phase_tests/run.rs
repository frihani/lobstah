use std::cell::RefCell;
use std::error::Error;
use std::fs;

use clap::Parser;
use serde_json::{Value, json};

use crate::maintain_cmd::all::{Ctx, run_all};
use crate::maintain_cmd::{MaintainCli, plan};
use crate::output::sink::Sink;
use crate::testdir::TestDir;

type Reply = Result<Value, Box<dyn Error>>;
type Answer = dyn Fn(&str) -> Reply;

const NOW_MS: i64 = 1_800_000_000_000;
const DAY: i64 = 86_400;

#[derive(Parser)]
struct Probe {
    #[command(flatten)]
    maintain: MaintainCli,
}

fn cli(args: &[&str]) -> MaintainCli {
    Probe::try_parse_from(std::iter::once("probe").chain(args.iter().copied())).unwrap().maintain
}

fn old_task(title: &str, days: i64) -> Value {
    json!({"id": format!("id-{title}"), "short_id": "s1", "title": title, "lifecycle": "OPEN",
        "updated_at": crate::timefmt::rfc3339(NOW_MS / 1000 - days * DAY)})
}

/// Runs the phases the flags name with a fake daemon. Returns the output, the methods called and the error.
fn run(args: &[&str], tasks: Option<&std::path::Path>, answer: &Answer) -> (String, Vec<String>, Option<String>) {
    let cli = cli(args);
    let plan = plan(&cli.phases).unwrap();
    let calls = RefCell::new(Vec::new());
    let call = |m: &str, _: &Value| {
        calls.borrow_mut().push(m.to_owned());
        answer(m)
    };
    let ctx = Ctx {
        call: &call,
        clock_ms: &|| NOW_MS,
        offset: 0,
        tasks_root: tasks,
        agent_root: None,
        stale_secs: 21 * DAY,
        dry_run: plan.dry_run,
    };
    let sink = Sink::default();
    let err = run_all(&ctx, &plan, &mut &sink).err().map(|e| e.to_string());
    (sink.text(), calls.into_inner(), err)
}

fn reply(method: &str) -> Value {
    match method {
        "task.list" => json!({"tasks": [old_task("Old", 30), old_task("Fresh", 1)]}),
        "search.reindex" => json!({"rows": 12, "turns": 5, "documents": 7}),
        _ => json!({}),
    }
}

const ANSWER: &Answer = &|m| Ok(reply(m));

#[test]
fn the_phase_flag_runs_one_phase_and_names_it() {
    let (text, calls, err) = run(&["--phase", "stale"], None, ANSWER);
    assert!(err.is_none());
    assert_eq!(calls, ["task.list"]);
    assert!(text.starts_with("stale: 1 open task idle longer than 3 weeks ("), "{text}");
    assert!(text.contains("  s1         Old\n    open, last active 4 weeks\n"), "{text}");
    let (text, calls, _) = run(&["--phase", "index"], None, ANSWER);
    assert_eq!(calls, ["search.reindex"]);
    assert!(text.starts_with("index: indexed 12 rows from 5 turns and 7 documents ("), "{text}");
}

#[test]
fn an_unknown_phase_is_refused_with_the_list() {
    let plan = plan(&cli(&["--phase", "nope"]).phases);
    let msg = plan.err().map(|e| e.to_string()).unwrap_or_default();
    assert_eq!(
        msg,
        "maintain: unknown phase \"nope\", want one of stale, folders, index, links, bets, reminders, idle-sessions, topics"
    );
}

#[test]
fn a_dry_run_skips_index_and_links_and_calls_no_writing_method() {
    let (text, calls, _) = run(&["--dry-run", "--phase", "index"], None, ANSWER);
    assert!(calls.is_empty(), "{calls:?}");
    assert!(text.starts_with("index: would rebuild the search index ("), "{text}");
    assert!(text.ends_with("\n(dry run: nothing written)\n"), "{text}");
    let dir = TestDir::new();
    fs::create_dir_all(dir.0.join("a")).unwrap();
    fs::write(dir.0.join("a/x.md"), "[[gone]]").unwrap();
    let (text, calls, _) = run(&["--dry-run", "--phase", "links"], Some(&dir.0), ANSWER);
    assert!(calls.is_empty());
    assert!(text.starts_with("links: would rebuild the link graph ("), "{text}");
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn a_failed_phase_sets_failed_and_the_later_phases_still_run() {
    let failing = |m: &str| -> Reply { if m == "task.list" { Err("daemon down".into()) } else { ANSWER(m) } };
    let (text, calls, err) = run(&["--json"], None, &failing);
    assert!(err.is_none());
    assert!(calls.contains(&"search.reindex".to_owned()), "{calls:?}");
    let one: Value = serde_json::from_str(text.trim_end()).unwrap();
    assert_eq!(text.trim_end().lines().count(), 1);
    assert_eq!(one["phases"]["stale"]["outcome"], "failed");
    assert!(one["phases"]["stale"]["error"].as_str().is_some_and(|e| e.contains("daemon down")));
    assert_eq!(one["phases"]["index"]["outcome"], "ok");
    assert_eq!(one["phases"]["folders"]["outcome"], "skipped");
    assert_eq!(one["phases"]["links"]["outcome"], "ok");
    assert_eq!(one["dry_run"], false);
    assert!(one["started_at"].as_str().is_some_and(|s| s.starts_with("2027-")), "{one}");
}

#[test]
fn more_than_ten_findings_print_ten_and_the_rest_as_a_count() {
    let many = |m: &str| -> Reply {
        if m != "task.list" {
            return ANSWER(m);
        }
        let tasks: Vec<Value> = (0..13).map(|i| old_task(&format!("T{i:02}"), 40)).collect();
        Ok(json!({"tasks": tasks}))
    };
    let (text, _, _) = run(&["--phase", "stale"], None, &many);
    assert!(text.starts_with("stale: 13 open tasks idle longer than 3 weeks ("), "{text}");
    assert_eq!(text.matches("    open, last active").count(), 10);
    assert!(text.contains("  and 3 more; --json lists every one\n"), "{text}");
    let (json_text, _, _) = run(&["--phase", "stale", "--json"], None, &many);
    let one: Value = serde_json::from_str(json_text.trim_end()).unwrap();
    assert_eq!(one["phases"]["stale"]["findings"].as_array().map(Vec::len), Some(13));
}

#[test]
fn a_missing_task_root_makes_folders_skipped_and_links_still_report() {
    let missing = TestDir::new().0.join("nope");
    let (text, _, _) = run(&["--phase", "folders"], Some(&missing), ANSWER);
    assert!(text.starts_with("folders: the task directory does not exist yet ("), "{text}");
    let (text, _, _) = run(&["--phase", "folders"], None, ANSWER);
    assert!(text.starts_with("folders: no task directory configured ("), "{text}");
    let (text, _, _) = run(&["--phase", "links"], Some(&missing), ANSWER);
    assert!(text.starts_with("links: 0 references across 0 resolvable targets, 0 dangling ("), "{text}");
}

#[test]
fn a_full_run_runs_the_four_phases_in_order_before_the_others() {
    let (text, calls, err) = run(&[], None, ANSWER);
    assert!(err.is_none());
    assert_eq!(&calls[..2], ["task.list", "search.reindex"]);
    let at = |p: &str| text.find(p).unwrap_or(usize::MAX);
    assert!(at("stale:") < at("folders:") && at("folders:") < at("index:") && at("index:") < at("links:"), "{text}");
}

#[test]
fn two_phases_run_in_the_standard_order_whatever_the_command_line_says() {
    let (text, calls, err) = run(&["--phase", "index", "--phase", "stale"], None, ANSWER);
    assert!(err.is_none());
    assert_eq!(calls, ["task.list", "search.reindex"]);
    let (stale, index) = (text.find("stale: "), text.find("index: "));
    assert!(stale.is_some() && stale < index, "{text}");
    let (_, calls, _) = run(&["--phase", "idle-sessions", "--phase", "reminders"], None, ANSWER);
    assert_eq!(calls, ["reminder.fire_due", "reminder.stop_idle"]);
}

#[test]
fn a_repeated_phase_runs_once() {
    let (_, calls, _) = run(&["--phase", "index", "--phase", "index"], None, ANSWER);
    assert_eq!(calls, ["search.reindex"]);
}

#[test]
fn an_unknown_phase_among_valid_ones_fails_before_any_call() {
    let msg = plan(&cli(&["--phase", "stale", "--phase", "nope", "--phase", "index"]).phases)
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(msg.starts_with("maintain: unknown phase \"nope\", want one of "), "{msg}");
}
