use std::fs;
use std::path::Path;

use super::*;
use crate::testdir::TestDir;

fn setup<'a>(dir: &'a Path, identity_env: Option<&'a str>) -> Setup<'a> {
    Setup {
        config_dir: dir,
        home: Some("/h"),
        identity_env,
        workspace_env: None,
        local_secs: 1_788_000_000,
        version: "9.9.9",
    }
}

fn workspace(dir: &Path) -> Agent {
    fs::create_dir_all(dir.join("ws")).unwrap();
    fs::write(dir.join("ws/IDENTITY.md"), "- Name: Pat Test").unwrap();
    Agent { workspace: Some(dir.join("ws").to_string_lossy().into_owned()), ..Agent::default() }
}

fn context_of(out: &Option<Value>) -> String {
    out.as_ref().and_then(|o| o["hookSpecificOutput"]["additionalContext"].as_str()).unwrap_or_default().to_owned()
}

#[test]
fn the_json_has_the_go_field_names_and_omits_empty_ones() {
    let full = hook_output("SessionStart", "ctx", "Title").unwrap();
    let fields: Vec<&str> = full["hookSpecificOutput"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(full.as_object().unwrap().len(), 1);
    assert_eq!(fields, ["additionalContext", "hookEventName", "sessionTitle"]);
    assert_eq!(full["hookSpecificOutput"]["hookEventName"], "SessionStart");
    let title_only = hook_output("SessionStart", "", "Title").unwrap();
    assert_eq!(title_only, json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "sessionTitle": "Title"}}));
    let ctx_only = hook_output("UserPromptSubmit", "ctx", "").unwrap();
    assert_eq!(
        ctx_only,
        json!({"hookSpecificOutput": {"hookEventName": "UserPromptSubmit", "additionalContext": "ctx"}})
    );
    assert_eq!(hook_output("SessionStart", "", ""), None);
}

#[test]
fn the_environment_values_follow_go_parse_bool() {
    for v in ["1", "t", "T", "TRUE", "true", "True"] {
        assert_eq!(parse_bool(v), Some(true), "{v}");
    }
    for v in ["0", "f", "F", "FALSE", "false", "False"] {
        assert_eq!(parse_bool(v), Some(false), "{v}");
    }
    for v in ["yes", "no", "on", "off", "tRuE", " 1", ""] {
        assert_eq!(parse_bool(v), None, "{v}");
    }
}

#[test]
fn the_environment_wins_over_the_key_and_a_bad_value_is_ignored() {
    let on = Agent::default();
    let off = Agent { identity: false, ..Agent::default() };
    assert!(identity_on(&on, None) && !identity_on(&off, None));
    assert!(!identity_on(&on, Some("false")) && identity_on(&off, Some("1")));
    assert!(identity_on(&on, Some("maybe")) && !identity_on(&off, Some("maybe")));
    assert!(identity_on(&on, Some("")) && !identity_on(&off, Some("")));
}

#[test]
fn identity_on_gives_the_snapshot_with_the_session_facts() {
    let t = TestDir::new();
    let cfg = workspace(&t.0);
    let out = session_start(&setup(&t.0, None), &cfg, ("Plan the move", "cli"), "/tasks/plan");
    let text = context_of(&out);
    assert!(text.contains("- Name: Pat Test"), "{text}");
    for fact in ["Task: Plan the move", "Task folder: /tasks/plan", "Started from: cli", "Lobstah 9.9.9"] {
        assert!(text.contains(fact), "{fact}");
    }
    assert_eq!(out.unwrap()["hookSpecificOutput"]["sessionTitle"], "Plan the move");
}

#[test]
fn identity_off_by_key_or_by_environment_gives_the_title_only() {
    let t = TestDir::new();
    let cfg = workspace(&t.0);
    let off = Agent { identity: false, ..cfg.clone() };
    let by_key = session_start(&setup(&t.0, None), &off, ("Plan", "cli"), "");
    let by_env = session_start(&setup(&t.0, Some("0")), &cfg, ("Plan", "cli"), "");
    assert_eq!(by_key, hook_output("SessionStart", "", "Plan"));
    assert_eq!(by_env, by_key);
    let back_on = session_start(&setup(&t.0, Some("true")), &off, ("Plan", "cli"), "");
    assert!(context_of(&back_on).contains("Pat Test"));
}

#[test]
fn a_placeholder_title_is_not_named_and_no_context_means_no_output() {
    let t = TestDir::new();
    let off = Agent { identity: false, ..Agent::default() };
    assert_eq!(session_start(&setup(&t.0, None), &off, ("Untitled task ab12cd", "cli"), ""), None);
    let on = session_start(&setup(&t.0, None), &workspace(&t.0), ("Untitled task ab12cd", "cli"), "");
    let text = context_of(&on);
    assert!(text.contains("Pat Test") && !text.contains("Untitled"), "{text}");
    assert!(on.unwrap()["hookSpecificOutput"].get("sessionTitle").is_none());
}

#[test]
fn a_missing_workspace_gives_no_snapshot_text() {
    let t = TestDir::new();
    let cfg = Agent { workspace: Some(t.0.join("nowhere").to_string_lossy().into_owned()), ..Agent::default() };
    let out = session_start(&setup(&t.0, None), &cfg, ("Plan", "cli"), "");
    assert!(!context_of(&out).contains("Pat Test"));
    assert!(out.is_some());
}

#[test]
fn a_bad_config_is_the_failure_path_and_the_log_line_holds_no_content() {
    let t = TestDir::new();
    assert_eq!(read_config(&t.0), Some(Agent::default()));
    fs::write(t.0.join("config.yaml"), "agent:\n  identity: perhaps\n  secret-marker: Hunter2\n").unwrap();
    assert_eq!(read_config(&t.0), None);
    fs::write(t.0.join("config.yaml"), "agent:\n  identity: false\n").unwrap();
    assert_eq!(read_config(&t.0).map(|a| a.identity), Some(false));
    assert!(!FAILED_LINE.contains("Hunter2") && !FAILED_LINE.contains('/') && !FAILED_LINE.contains("config.yaml"));
}

#[test]
fn day_stamps_are_local_with_today_first() {
    // 2026-09-08 00:30 local, written as seconds.
    let local = timefmt::epoch_secs("2026-09-08T00:30:00").unwrap();
    assert_eq!(local_days(local, 2), ["2026-09-08", "2026-09-07"]);
    assert_eq!(local_days(local, 3), ["2026-09-08", "2026-09-07", "2026-09-06"]);
    assert!(local_days(local, 0).is_empty() && local_days(local, -4).is_empty());
    assert_eq!(local_days(local, 1000).len(), 366);
    assert_eq!(local_days(timefmt::epoch_secs("2026-03-01T10:00:00").unwrap(), 2), ["2026-03-01", "2026-02-28"]);
    let utc = timefmt::epoch_secs("2026-09-07T23:30:00").unwrap();
    assert_eq!(local_days(utc + 3600, 1), ["2026-09-08"]);
}

#[test]
fn the_task_folder_hand_off_text_matches_go() {
    let out = promotion("Fix \"it\"", "/t/fix").unwrap();
    let h = &out["hookSpecificOutput"];
    assert_eq!(h["hookEventName"], "UserPromptSubmit");
    assert_eq!(h["sessionTitle"], "Fix \"it\"");
    assert_eq!(
        h["additionalContext"],
        "This session is Lobstah task \"Fix \\\"it\\\"\". Its task folder is /t/fix. Put durable notes and artifacts for this task there."
    );
    assert_eq!(promotion("Fix", ""), hook_output("UserPromptSubmit", "", "Fix"));
    assert_eq!(go_quote("a\tb\\c\u{1}é"), "\"a\\tb\\\\c\\x01é\"");
}

fn tzif(offset: i32, transitions: &[(i64, u8)], types: &[i32]) -> Vec<u8> {
    let _ = offset;
    tzif_with(transitions, types, None)
}

/// A TZif file with an optional footer between two newline bytes.
fn tzif_with(transitions: &[(i64, u8)], types: &[i32], footer: Option<&[u8]>) -> Vec<u8> {
    let head = |t: usize, ty: usize| -> Vec<u8> {
        let mut h = b"TZif2".to_vec(); // no-mut: built in place
        h.extend([0u8; 15]);
        for n in [0, 0, 0, t, ty, 4] {
            h.extend(u32::try_from(n).unwrap().to_be_bytes());
        }
        h
    };
    let mut out = head(0, 1); // no-mut: built in place
    out.extend([0u8; 6 + 4]);
    out.extend(head(transitions.len(), types.len()));
    out.extend(transitions.iter().flat_map(|(t, _)| t.to_be_bytes()));
    out.extend(transitions.iter().map(|(_, k)| *k));
    out.extend(types.iter().flat_map(|o| o.to_be_bytes().into_iter().chain([0, 0])));
    out.extend(*b"UTC\0");
    if let Some(f) = footer {
        out.push(b'\n');
        out.extend(f);
        out.push(b'\n');
    }
    out
}

#[test]
fn the_zone_offset_comes_from_the_transition_in_force() {
    let file = tzif(0, &[(1000, 1), (2000, 0)], &[-18_000, -14_400]);
    assert_eq!(zone::offset_in(&file, 500), Some(-18_000));
    assert_eq!(zone::offset_in(&file, 1500), Some(-14_400));
    assert_eq!(zone::offset_in(&file, 9000), Some(-18_000));
    assert_eq!(zone::offset_in(&tzif(0, &[], &[3600]), 5), Some(3600));
    assert_eq!(zone::offset_in(b"junk", 5), None);
    let read = |_: &Path| Some(file.clone());
    assert_eq!(zone::offset_at(None, read, 1500), -14_400);
    assert_eq!(zone::offset_at(Some(""), read, 1500), 0);
    assert_eq!(zone::offset_at(Some("../x"), read, 1500), 0);
    assert_eq!(zone::offset_at(None, |_: &Path| None, 1500), 0);
}

/// A slim file: one listed transition long ago, then only the footer.
fn slim(footer: &[u8]) -> Vec<u8> {
    tzif_with(&[(1000, 0)], &[0], Some(footer))
}

fn at(footer: &[u8], t: i64) -> Option<i64> {
    zone::offset_in(&slim(footer), t)
}

// Unix times, from 2026-01-01 = 1_767_225_600 (20_454 days * 86_400) plus day-of-year * 86_400 plus the hour:
// 2026-03-08 07:00 UTC = 1_767_225_600 + 66 * 86_400 + 7 * 3600 = 1_772_953_200 (checked with `date -u -d @`).
const NY_START: i64 = 1_772_953_200;
// 2026-11-01 06:00 UTC = 1_767_225_600 + 304 * 86_400 + 6 * 3600.
const NY_END: i64 = 1_793_512_800;
// 2026-07-01 00:00 UTC, 2026-12-12 00:00 UTC, 2026-01-15 00:00 UTC, 2026-07-15 00:00 UTC.
const JUL_1: i64 = 1_782_864_000;
const DEC_12: i64 = 1_797_033_600;
const JAN_15: i64 = 1_768_435_200;
const JUL_15: i64 = 1_784_073_600;
// 2026-03-01 07:00 UTC (Jn 60, n 59) and 2026-03-29 07:00, 2026-10-25 06:00 UTC (last Sundays).
const MAR_1: i64 = 1_772_348_400;
const MAR_29: i64 = 1_774_767_600;
const OCT_25: i64 = 1_792_908_000;

#[test]
fn a_slim_file_reads_the_footer_after_the_last_transition() {
    let ny = b"EST5EDT,M3.2.0,M11.1.0";
    assert_eq!(at(ny, NY_START - 1), Some(-18_000));
    assert_eq!(at(ny, NY_START), Some(-14_400));
    assert_eq!(at(ny, NY_END - 1), Some(-14_400));
    assert_eq!(at(ny, NY_END), Some(-18_000));
    assert_eq!(at(ny, JUL_1), Some(-14_400));
    assert_eq!(at(ny, DEC_12), Some(-18_000));
}

#[test]
fn the_southern_hemisphere_and_odd_rules_read_the_footer() {
    let au = b"AEST-10AEDT,M10.1.0,M4.1.0/3";
    assert_eq!(at(au, JAN_15), Some(39_600));
    assert_eq!(at(au, JUL_15), Some(36_000));
    let gl = b"<-02>2<-01>,M3.5.0/-1,M10.5.0/0";
    assert_eq!(at(gl, JUL_1), Some(-3600));
    assert_eq!(at(gl, DEC_12), Some(-7200));
    assert_eq!(at(b"<+03>-3", JUL_1), Some(10_800));
    assert_eq!(at(b"JST-9", JUL_1), Some(32_400));
    assert_eq!(at(b"<+0530>-5:30", JUL_1), Some(19_800));
}

#[test]
fn the_day_of_year_forms_read_the_footer() {
    for ny in [&b"EST5EDT,J60,J305"[..], &b"EST5EDT,59,304"[..]] {
        assert_eq!(at(ny, MAR_1 - 1), Some(-18_000));
        assert_eq!(at(ny, MAR_1), Some(-14_400));
        assert_eq!(at(ny, NY_END - 1), Some(-14_400));
        assert_eq!(at(ny, NY_END), Some(-18_000));
    }
}

#[test]
fn week_five_is_the_last_weekday_of_a_month_with_four_or_five() {
    // March 2026 has five Sundays (the 29th is the last); October 2026 has four (the 25th).
    let last = b"EST5EDT,M3.5.0,M10.5.0";
    assert_eq!(at(last, MAR_29 - 1), Some(-18_000));
    assert_eq!(at(last, MAR_29), Some(-14_400));
    assert_eq!(at(last, OCT_25 - 1), Some(-14_400));
    assert_eq!(at(last, OCT_25), Some(-18_000));
}

#[test]
fn a_time_before_the_last_transition_uses_the_listed_data() {
    let file = tzif_with(&[(1000, 1), (2_000_000_000, 0)], &[-18_000, -14_400], Some(b"EST5EDT,M3.2.0,M11.1.0"));
    assert_eq!(zone::offset_in(&file, 1500), Some(-14_400));
    assert_eq!(zone::offset_in(&file, NY_START), Some(-14_400));
    assert_eq!(zone::offset_in(&file, 2_000_000_000), Some(-14_400));
    assert_eq!(zone::offset_in(&file, 2_020_000_000), Some(-18_000));
    let none = tzif_with(&[], &[0], Some(b"JST-9"));
    assert_eq!(zone::offset_in(&none, JUL_1), Some(32_400));
}

#[test]
fn a_bad_footer_gives_the_last_listed_type_and_never_panics() {
    let long = "A".repeat(100_000);
    let bad: [&[u8]; 9] = [
        b"",
        b",",
        b"M13.1.0",
        b"EST5EDT,M3.2.0",
        b"EST5EDT,M3.2.0,",
        b"EST5EDT",
        long.as_bytes(),
        b"\xff\xfe\xfd5EDT,M3.2.0,M11.1.0",
        b"EST5EDT,M3.6.0,M11.1.7",
    ];
    for footer in bad {
        assert_eq!(at(footer, JUL_1), Some(0), "{footer:?}");
    }
    let file = slim(b"EST5EDT,M3.2.0,M11.1.0");
    for n in 0..file.len() {
        let _ = zone::offset_in(file.get(..n).unwrap(), JUL_1);
    }
    assert_eq!(at(b"EST5EDT,M3.2.0,M11.1.0", i64::MAX), Some(0));
    assert_eq!(at(b"EST5EDT,M3.2.0,M11.1.0", i64::MIN), Some(0));
    assert_eq!(at(b"GMT0BST,M3.5.0/1,M10.5.0", i64::MIN), Some(0));
    assert_eq!(at(b"GMT0BST,M3.5.0/1,M10.5.0", i64::MAX), Some(0));
    assert_eq!(at(b"CET-1CEST,M3.5.0,M10.5.0/3", i64::MIN), Some(0));
    assert_eq!(at(b"CET-1CEST,M3.5.0,M10.5.0/3", i64::MAX), Some(0));
}

#[test]
fn a_file_with_no_transition_and_an_extreme_time_never_panics() {
    let footers: [&[u8]; 3] = [b"GMT0BST,M3.5.0/1,M10.5.0", b"EST5EDT,M3.2.0,M11.1.0", b"CET-1CEST,M3.5.0,M10.5.0/3"];
    for footer in footers {
        let file = tzif_with(&[], &[0], Some(footer));
        for t in [i64::MIN, i64::MIN + 1, i64::MAX] {
            assert_eq!(zone::offset_in(&file, t), Some(0), "{footer:?} {t}");
        }
    }
    let uk = tzif_with(&[], &[0], Some(b"GMT0BST,M3.5.0/1,M10.5.0"));
    assert_eq!(zone::offset_in(&uk, 1_784_116_800), Some(3600));
    assert_eq!(zone::offset_in(&uk, 1_768_478_400), Some(0));
}

#[test]
fn the_first_prompt_has_the_title_the_folder_sentence_and_the_block_after_a_blank_line() {
    let out = first_prompt("Fix it", "/t/fix-it", Some("BLOCK")).unwrap();
    let sentence = "This session is Lobstah task \"Fix it\". Its task folder is /t/fix-it. Put durable notes and artifacts for this task there.";
    assert_eq!(
        out,
        json!({"hookSpecificOutput": {
            "hookEventName": "UserPromptSubmit",
            "additionalContext": format!("{sentence}\n\nBLOCK"),
            "sessionTitle": "Fix it"
        }})
    );
}

#[test]
fn the_block_stands_alone_when_the_folder_sentence_is_empty_and_is_optional() {
    let out = first_prompt("Fix it", "", Some("BLOCK")).unwrap();
    assert_eq!(out["hookSpecificOutput"]["additionalContext"], "BLOCK");
    let none = first_prompt("Fix it", "", None).unwrap();
    assert!(none["hookSpecificOutput"].get("additionalContext").is_none());
}

#[test]
fn an_unpromoted_first_prompt_keeps_the_pointers_block_and_names_no_title() {
    let out = first_output("Untitled task 000001", "/t/x", Some("BLOCK")).unwrap();
    let h = &out["hookSpecificOutput"];
    assert_eq!((h["additionalContext"].as_str(), h.get("sessionTitle")), (Some("BLOCK"), None));
    assert_eq!(first_output("Untitled task 000001", "/t/x", None), None);
}
