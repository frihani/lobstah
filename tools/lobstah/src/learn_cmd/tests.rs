use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::*;
use crate::testdir::TestDir;

fn words(s: &str) -> Vec<String> {
    s.split(' ').map(str::to_owned).collect()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Runs the whole command on `root` for `day`. Returns stdout, or the error text.
fn go(root: &Path, day: &str, args: &[&str], title: Option<&str>) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let parsed = parse(&args)?;
    let mut out = Vec::new(); // no-mut: the command writes into it
    let lookup = |_: &str| title.map(str::to_owned);
    execute(&mut out, Some(root), day, parsed, &lookup).map_err(|e| e.to_string())?;
    Ok(String::from_utf8(out).unwrap())
}

fn fail(args: &[&str]) -> String {
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    parse(&args).unwrap_err()
}

#[test]
fn full_example_writes_one_line_and_prints_line_then_path() {
    let t = TestDir::new();
    let out = go(
        &t.0,
        "2026-12-12",
        &["-t", "pitfall", "-c", "7", "--task", "fix-login", "Do", "not", "retry", "on", "401"],
        Some("Fix login"),
    )
    .unwrap();
    let line = "- **pitfall** (confidence 7, observed, task: Fix login) Do not retry on 401";
    let path = t.0.join("memory/2026-12-12.md");
    assert_eq!(out, format!("{line}\n{}\n", path.display()));
    assert_eq!(fs::read_to_string(&path).unwrap(), format!("{line}\n"));
}

#[test]
fn long_flags_and_equals_forms_give_the_same_bytes() {
    let t = TestDir::new();
    go(&t.0, "d", &["--type", "pitfall", "--confidence", "7", "--source", "inferred", "Do X"], None).unwrap();
    go(&t.0, "e", &["--type=pitfall", "--confidence=7", "--source=inferred", "Do X"], None).unwrap();
    let want = "- **pitfall** (confidence 7, inferred) Do X\n";
    assert_eq!(fs::read_to_string(t.0.join("memory/d.md")).unwrap(), want);
    assert_eq!(fs::read_to_string(t.0.join("memory/e.md")).unwrap(), want);
}

#[test]
fn short_flags_and_default_source_and_confidence() {
    let t = TestDir::new();
    go(&t.0, "d", &["-t", "tool", "-s", "user-stated", "Use rg"], None).unwrap();
    go(&t.0, "d", &["-t", "tool", "Use fd"], None).unwrap();
    let want = "- **tool** (confidence 5, user-stated) Use rg\n- **tool** (confidence 5, observed) Use fd\n";
    assert_eq!(fs::read_to_string(t.0.join("memory/d.md")).unwrap(), want);
}

#[test]
fn every_type_is_accepted_and_type_is_lowercased() {
    let t = TestDir::new();
    for kind in TYPES {
        go(&t.0, "d", &["--type", &kind.to_uppercase(), "x"], None).unwrap();
    }
    let got = fs::read_to_string(t.0.join("memory/d.md")).unwrap();
    let lines: Vec<String> = TYPES.iter().map(|k| format!("- **{k}** (confidence 5, observed) x\n")).collect();
    assert_eq!(got, lines.concat());
}

#[test]
fn confidence_zero_gives_five_and_eleven_fails() {
    let t = TestDir::new();
    let out = go(&t.0, "d", &["-t", "tool", "-c", "0", "x"], None).unwrap();
    assert!(out.starts_with("- **tool** (confidence 5, observed) x\n"));
    assert_eq!(fail(&["-t", "tool", "-c", "11", "x"]), "learn: confidence 11 is outside 1 to 10");
    assert_eq!(fail(&["-t", "tool", "-c", "-3", "x"]), "learn: confidence -3 is outside 1 to 10");
}

#[test]
fn bad_values_give_the_exact_texts() {
    let kinds = "pattern, pitfall, preference, architecture, tool, operational, investigation";
    assert_eq!(fail(&["-c", "abc", "x"]), "learn: confidence \"abc\" is not a number");
    assert_eq!(fail(&["--bogus", "x"]), "learn: unknown flag --bogus");
    assert_eq!(fail(&["--type"]), "learn: --type needs a value");
    assert_eq!(fail(&["-c"]), "learn: -c needs a value");
    assert_eq!(fail(&["x"]), format!("learn: --type is required, one of {kinds}"));
    assert_eq!(fail(&["-t", "nope", "x"]), format!("learn: unknown type \"nope\", want one of {kinds}"));
    assert_eq!(
        fail(&["-t", "tool", "-s", "bogus", "x"]),
        "learn: unknown source \"bogus\", want one of observed, user-stated, inferred"
    );
    assert_eq!(fail(&["-t", "tool"]), "learn: nothing to record");
    assert_eq!(fail(&["-t", "tool", "  "]), "learn: nothing to record");
    let long = "a".repeat(2001);
    assert_eq!(
        fail(&["-t", "tool", &long]),
        "learn: entry is 2001 characters, over the 2000 limit; put it in the task folder instead"
    );
}

#[test]
fn a_bad_entry_writes_no_file_and_2000_runes_pass() {
    let t = TestDir::new();
    assert!(go(&t.0, "d", &["x"], None).is_err());
    assert!(!t.0.join("memory").exists());
    let ok = "é".repeat(2000);
    go(&t.0, "d", &["-t", "tool", &ok], None).unwrap();
    assert_eq!(fail(&["-t", "tool", &"é".repeat(2001)]).split(' ').nth(3), Some("2001"));
}

#[test]
fn help_and_empty_text_and_type_print_the_usage() {
    let usage = "learn: record one thing worth keeping\n\nusage: lobstah learn --type <type> [--confidence 1-10] [--source <source>] [--task <task>] <text>\n\n  --type        pattern | pitfall | preference | architecture | tool | operational | investigation\n  --confidence  1 to 10, default 5\n  --source      observed | user-stated | inferred, default observed\n  --task        attribute the entry to a task\n\nThe entry is appended to the agent workspace's memory/YYYY-MM-DD.md, which the\nnext session reads back. Existing entries are never rewritten.";
    assert_eq!(fail(&["--help"]), usage);
    assert_eq!(fail(&["-h"]), usage);
    assert_eq!(fail(&[]), usage);
    assert_eq!(fail(&["  "]), usage);
}

#[test]
fn text_is_one_line_and_words_join_with_one_space() {
    let t = TestDir::new();
    go(&t.0, "d", &["-t", "tool", "a\r\nb\tc\rd\n\n e   f "], None).unwrap();
    go(&t.0, "d", &["-t", "tool", "one", "", "two"], None).unwrap();
    let got = fs::read_to_string(t.0.join("memory/d.md")).unwrap();
    assert_eq!(got, "- **tool** (confidence 5, observed) a b c d e f\n- **tool** (confidence 5, observed) one two\n");
}

#[test]
fn task_title_is_added_collapsed_and_an_unknown_selector_adds_nothing() {
    let t = TestDir::new();
    go(&t.0, "d", &["-t", "tool", "--task", "a", "x"], Some("Fix\n the  login")).unwrap();
    go(&t.0, "d", &["-t", "tool", "--task=zzz", "y"], None).unwrap();
    go(&t.0, "d", &["-t", "tool", "z"], Some("ignored without --task")).unwrap();
    let got = fs::read_to_string(t.0.join("memory/d.md")).unwrap();
    let want = "- **tool** (confidence 5, observed, task: Fix the login) x\n- **tool** (confidence 5, observed) y\n- **tool** (confidence 5, observed) z\n";
    assert_eq!(got, want);
}

#[test]
fn a_second_entry_appends_and_keeps_the_first_line() {
    let t = TestDir::new();
    go(&t.0, "d", &["-t", "tool", "first"], None).unwrap();
    let path = t.0.join("memory/d.md");
    fs::write(&path, format!("hand note\n{}", fs::read_to_string(&path).unwrap())).unwrap();
    go(&t.0, "d", &["-t", "tool", "second"], None).unwrap();
    let want = "hand note\n- **tool** (confidence 5, observed) first\n- **tool** (confidence 5, observed) second\n";
    assert_eq!(fs::read_to_string(&path).unwrap(), want);
}

#[test]
fn the_file_is_0600_and_the_new_folders_are_0700() {
    let t = TestDir::new();
    let root = t.0.join("ws");
    go(&root, "d", &["-t", "tool", "x"], None).unwrap();
    assert_eq!(mode(&root.join("memory/d.md")), 0o600);
    assert_eq!(mode(&root.join("memory")), 0o700);
    assert_eq!(mode(&root), 0o700);
}

#[test]
fn the_file_name_uses_the_local_day_not_the_utc_day() {
    let t = TestDir::new();
    let utc = 1_797_127_200; // 2026-12-13T02:00:00Z
    let day = crate::hook_permission::start::local_days(utc - 5 * 3600, 1).pop().unwrap();
    assert_eq!(day, "2026-12-12");
    assert_eq!(crate::hook_permission::start::local_days(utc, 1).pop().unwrap(), "2026-12-13");
    go(&t.0, &day, &["-t", "tool", "x"], None).unwrap();
    assert!(t.0.join("memory/2026-12-12.md").is_file());
    assert!(!t.0.join("memory/2026-12-13.md").exists());
}

#[test]
fn no_workspace_root_fails_and_io_errors_have_the_go_prefixes() {
    let parsed = parse(&words("-t tool x")).unwrap();
    let err = execute(&mut Vec::new(), None, "d", parsed, &|_| None).unwrap_err().to_string();
    assert_eq!(err, "learn: no agent workspace configured");
    let t = TestDir::new();
    fs::write(t.0.join("memory"), "a file").unwrap();
    let err = go(&t.0, "d", &["-t", "tool", "x"], None).unwrap_err();
    assert!(err.starts_with("create the memory directory: "), "{err}");
    fs::remove_file(t.0.join("memory")).unwrap();
    fs::create_dir_all(t.0.join("memory/d.md")).unwrap();
    let err = go(&t.0, "d", &["-t", "tool", "x"], None).unwrap_err();
    assert!(err.starts_with("open the daily memory file: "), "{err}");
}

fn via_cli(args: &[&str]) -> (std::process::ExitCode, String, String) {
    use crate::output::sink::Sink;
    let owned: Vec<String> = std::iter::once("learn").chain(args.iter().copied()).map(str::to_owned).collect();
    let (out, err) = (Sink::default(), Sink::default());
    let env = lobstah_claude::hooks::HookEnv::default();
    let code = crate::cli::run(&owned, &env, &mut std::io::empty(), &mut &out, &mut &err);
    (code, out.text(), err.text())
}

#[test]
fn the_cli_exits_1_with_the_prefixed_text_for_help_and_for_bad_values() {
    let one = std::process::ExitCode::from(1);
    let (code, out, err) = via_cli(&["--help"]);
    assert_eq!((format!("{code:?}"), out.as_str()), (format!("{one:?}"), ""));
    assert!(err.starts_with("lobstah: learn: record one thing worth keeping\n\nusage: lobstah learn"), "{err}");
    let (code, _, err) = via_cli(&["-t", "tool", "-c", "x", "y"]);
    assert_eq!(format!("{code:?}"), format!("{one:?}"));
    assert_eq!(err, "lobstah: learn: confidence \"x\" is not a number\n");
    let (_, _, err) = via_cli(&["--bogus"]);
    assert_eq!(err, "lobstah: learn: unknown flag --bogus\n");
}
